use bevy::prelude::Resource;

#[derive(Clone, Debug, Default)]
pub struct GpuMetrics {
    pub busy_percent: Option<u8>,
    pub busy_engine: Option<String>,
    pub busy_scope: Option<&'static str>,
    pub vram_used_bytes: Option<u64>,
    pub vram_total_bytes: Option<u64>,
}

#[cfg(any(windows, target_os = "linux"))]
use std::{
    sync::{mpsc, Mutex},
    thread,
};

#[derive(Resource, Default)]
pub struct GpuTelemetry {
    poll_elapsed: f32,
    metrics: GpuMetrics,
    #[cfg(any(windows, target_os = "linux"))]
    worker: Option<TelemetryWorker>,
    #[cfg(any(windows, target_os = "linux"))]
    worker_failed: bool,
}

impl GpuTelemetry {
    pub fn metrics(&self) -> &GpuMetrics {
        &self.metrics
    }

    /// Check the cached response without blocking the frame. PDH and DRM IO
    /// run on a single dedicated worker only when the HUD/benchmark requests it.
    pub fn poll_if_due(&mut self, delta_secs: f32) {
        self.poll_elapsed += delta_secs.max(0.0);
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(worker) = &mut self.worker {
            let response = worker.results.get_mut().map(|receiver| receiver.try_recv());
            match response {
                Ok(Ok(metrics)) => {
                    self.metrics = metrics;
                    worker.in_flight = false;
                }
                Ok(Err(mpsc::TryRecvError::Empty)) => {}
                _ => {
                    self.worker_failed = true;
                    self.metrics = GpuMetrics::default();
                    self.worker = None;
                }
            }
        }
        if self.poll_elapsed < 0.5 {
            return;
        }
        self.poll_elapsed %= 0.5;
        #[cfg(any(windows, target_os = "linux"))]
        if !self.worker_failed {
            if self.worker.is_none() {
                match TelemetryWorker::spawn() {
                    Ok(worker) => self.worker = Some(worker),
                    Err(error) => {
                        bevy::log::warn!("Could not start GPU telemetry worker: {error}");
                        self.worker_failed = true;
                    }
                }
            }
            if let Some(worker) = &mut self.worker {
                if !worker.in_flight && worker.requests.try_send(()).is_ok() {
                    worker.in_flight = true;
                }
            }
        }
    }
}

#[cfg(any(windows, target_os = "linux"))]
struct TelemetryWorker {
    requests: mpsc::SyncSender<()>,
    results: Mutex<mpsc::Receiver<GpuMetrics>>,
    in_flight: bool,
}

#[cfg(any(windows, target_os = "linux"))]
impl TelemetryWorker {
    fn spawn() -> std::io::Result<Self> {
        let (requests, request_rx) = mpsc::sync_channel(1);
        let (result_tx, results) = mpsc::sync_channel(1);
        // Dropping the request sender on shutdown allows the detached thread to exit.
        let _worker = thread::Builder::new()
            .name("pbc-gpu-telemetry".into())
            .spawn(move || {
                #[cfg(windows)]
                let mut poller = WindowsPoller::default();
                while request_rx.recv().is_ok() {
                    #[cfg(windows)]
                    let metrics = poller.poll_windows();
                    #[cfg(target_os = "linux")]
                    let metrics = poll_linux_drm();
                    if result_tx.send(metrics).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            requests,
            results: Mutex::new(results),
            in_flight: false,
        })
    }
}

#[cfg(windows)]
#[derive(Default)]
struct WindowsPoller {
    windows_query: Option<WindowsGpuQuery>,
    last_windows_error: Option<u32>,
    windows_init_failed: bool,
}

#[cfg(windows)]
impl WindowsPoller {
    fn poll_windows(&mut self) -> GpuMetrics {
        use bevy::log::warn;

        if self.windows_query.is_none() && !self.windows_init_failed {
            match WindowsGpuQuery::new() {
                Ok(query) => self.windows_query = Some(query),
                Err(status) => {
                    self.windows_init_failed = true;
                    warn!("Could not initialize Windows GPU Engine counters ({}; PDH status 0x{status:08X}); GPU utilization will be unavailable.", pdh_status_description(status));
                }
            }
        }

        let Some(query) = self.windows_query.as_ref() else {
            return GpuMetrics::default();
        };
        match query.sample() {
            Ok(metrics) => {
                self.last_windows_error = None;
                metrics
            }
            Err(status) => {
                if self.last_windows_error != Some(status) {
                    warn!("Could not read Windows GPU Engine counters ({}; PDH status 0x{status:08X}); GPU utilization will be unavailable.", pdh_status_description(status));
                    self.last_windows_error = Some(status);
                }
                GpuMetrics::default()
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn poll_linux_drm() -> GpuMetrics {
    use std::{fs, path::Path};

    fn read_u64(path: &Path) -> Option<u64> {
        fs::read_to_string(path)
            .ok()
            .and_then(|contents| contents.trim().parse::<u64>().ok())
    }

    let mut metrics = GpuMetrics::default();
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return metrics;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let device = entry.path().join("device");
        metrics.vram_used_bytes = read_u64(&device.join("mem_info_vram_used"));
        metrics.vram_total_bytes = read_u64(&device.join("mem_info_vram_total"));
        metrics.busy_percent =
            read_u64(&device.join("gpu_busy_percent")).map(|value| value.min(100) as u8);
        if metrics.busy_percent.is_some()
            || metrics.vram_used_bytes.is_some()
            || metrics.vram_total_bytes.is_some()
        {
            metrics.busy_scope = metrics.busy_percent.map(|_| "system DRM");
            break;
        }
    }
    metrics
}

#[cfg(windows)]
struct WindowsGpuQuery {
    query: usize,
    engine_counter: usize,
}

#[cfg(windows)]
impl WindowsGpuQuery {
    fn new() -> Result<Self, u32> {
        use std::{os::windows::ffi::OsStrExt, ptr};
        use windows_sys::Win32::System::Performance::{
            PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhOpenQueryW, PDH_HCOUNTER,
            PDH_HQUERY,
        };

        let mut query: PDH_HQUERY = ptr::null_mut();
        let status = unsafe { PdhOpenQueryW(ptr::null(), 0, &mut query) };
        if status != 0 {
            return Err(status);
        }

        let path = std::ffi::OsStr::new(r"\GPU Engine(*)\Utilization Percentage")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let mut counter: PDH_HCOUNTER = ptr::null_mut();
        let status = unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) };
        if status != 0 {
            unsafe {
                PdhCloseQuery(query);
            }
            return Err(status);
        }

        // Establish the baseline; PDH rate counters require two samples to format.
        let status = unsafe { PdhCollectQueryData(query) };
        if status != 0 {
            unsafe {
                PdhCloseQuery(query);
            }
            return Err(status);
        }

        Ok(Self {
            query: query as usize,
            engine_counter: counter as usize,
        })
    }

    fn sample(&self) -> Result<GpuMetrics, u32> {
        use std::{mem, ptr};
        use windows_sys::Win32::System::Performance::{
            PdhCollectQueryData, PdhGetFormattedCounterArrayW, PDH_CSTATUS_INVALID_DATA,
            PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W,
            PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
        };

        let query = self.query as PDH_HQUERY;
        let counter = self.engine_counter as PDH_HCOUNTER;
        let status = unsafe { PdhCollectQueryData(query) };
        if status != 0 {
            return Err(status);
        }

        let mut buffer_size = 0u32;
        let mut item_count = 0u32;
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut buffer_size,
                &mut item_count,
                ptr::null_mut(),
            )
        };
        if status != PDH_MORE_DATA && status != 0 && status != PDH_CSTATUS_INVALID_DATA {
            return Err(status);
        }
        if buffer_size == 0 || item_count == 0 {
            if status == PDH_CSTATUS_INVALID_DATA {
                return Err(status);
            }
            return Ok(GpuMetrics::default());
        }

        let item_capacity =
            (buffer_size as usize).div_ceil(mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>());
        let mut items = Vec::<PDH_FMT_COUNTERVALUE_ITEM_W>::with_capacity(item_capacity);
        let status = unsafe {
            PdhGetFormattedCounterArrayW(
                counter,
                PDH_FMT_DOUBLE,
                &mut buffer_size,
                &mut item_count,
                items.as_mut_ptr(),
            )
        };
        if status != 0 && status != PDH_CSTATUS_INVALID_DATA {
            return Err(status);
        }
        if item_count as usize > items.capacity() {
            return Err(PDH_MORE_DATA);
        }
        unsafe {
            items.set_len(item_count as usize);
        }

        let pid_marker = format!("pid_{}_", std::process::id());
        let mut busiest: Option<(f64, &'static str)> = None;
        let mut saw_process_instance = false;
        for item in &items {
            if item.szName.is_null() {
                continue;
            }
            let instance = unsafe {
                let mut len = 0;
                while *item.szName.add(len) != 0 {
                    len += 1;
                }
                String::from_utf16_lossy(std::slice::from_raw_parts(item.szName, len))
            };
            if !instance.contains(&pid_marker) {
                continue;
            }
            saw_process_instance = true;
            if !matches!(
                item.FmtValue.CStatus,
                PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
            ) {
                continue;
            }
            let Some(engine) = engine_type(&instance) else {
                continue;
            };
            let value = unsafe { item.FmtValue.Anonymous.doubleValue };
            if value.is_finite() && busiest.map_or(true, |(current, _)| value > current) {
                busiest = Some((value.clamp(0.0, 100.0), engine));
            }
        }

        let mut metrics = GpuMetrics::default();
        if let Some((busy, engine)) = busiest {
            metrics.busy_percent = Some(busy.round() as u8);
            metrics.busy_engine = Some(engine.to_string());
            metrics.busy_scope = Some("per-process WDDM");
        } else if status == PDH_CSTATUS_INVALID_DATA || saw_process_instance {
            return Err(PDH_CSTATUS_INVALID_DATA);
        }
        Ok(metrics)
    }
}

#[cfg(windows)]
impl Drop for WindowsGpuQuery {
    fn drop(&mut self) {
        use windows_sys::Win32::System::Performance::{PdhCloseQuery, PDH_HQUERY};

        unsafe {
            PdhCloseQuery(self.query as PDH_HQUERY);
        }
    }
}

#[cfg(windows)]
fn pdh_status_description(status: u32) -> &'static str {
    use windows_sys::Win32::System::Performance::PDH_CSTATUS_INVALID_DATA;

    if status == PDH_CSTATUS_INVALID_DATA {
        "counter data is not valid"
    } else {
        "PDH query error"
    }
}

#[cfg(windows)]
fn engine_type(instance: &str) -> Option<&'static str> {
    let instance = instance.to_ascii_lowercase();
    [
        ("engtype_3d", "3D"),
        ("engtype_compute", "Compute"),
        ("engtype_copy", "Copy"),
        ("engtype_video decode", "Video Decode"),
        ("engtype_video encode", "Video Encode"),
    ]
    .into_iter()
    .find_map(|(marker, label)| instance.contains(marker).then_some(label))
}

#[cfg(test)]
mod tests {
    use super::engine_type;

    #[test]
    fn identifies_wddm_engine_types() {
        assert_eq!(
            engine_type("pid_1234_luid_0x00000000_0x00000000_phys_0_eng_0_engtype_3d"),
            Some("3D")
        );
        assert_eq!(
            engine_type("pid_1234_luid_0x00000000_0x00000000_phys_0_eng_1_engtype_compute"),
            Some("Compute")
        );
        assert_eq!(
            engine_type("pid_1234_luid_0x00000000_0x00000000_phys_0_eng_2_engtype_other"),
            None
        );
    }
}
