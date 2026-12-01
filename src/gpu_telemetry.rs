use bevy::prelude::Resource;

#[derive(Clone, Debug, Default)]
pub struct GpuMetrics {
    pub busy_percent: Option<u8>,
    pub busy_engine: Option<String>,
    pub busy_scope: Option<&'static str>,
    pub vram_used_bytes: Option<u64>,
    pub vram_total_bytes: Option<u64>,
}

#[derive(Resource, Default)]
pub struct GpuTelemetry {
    poll_elapsed: f32,
    metrics: GpuMetrics,
    #[cfg(windows)]
    windows_query: Option<WindowsGpuQuery>,
    #[cfg(windows)]
    last_windows_error: Option<u32>,
    #[cfg(windows)]
    windows_init_failed: bool,
}

impl GpuTelemetry {
    pub fn metrics(&self) -> &GpuMetrics {
        &self.metrics
    }

    pub fn poll_if_due(&mut self, delta_secs: f32) {
        self.poll_elapsed += delta_secs.max(0.0);
        if self.poll_elapsed < 0.5 {
            return;
        }
        self.poll_elapsed %= 0.5;

        #[cfg(windows)]
        {
            self.metrics = self.poll_windows();
        }
        #[cfg(target_os = "linux")]
        {
            self.metrics = poll_linux_drm();
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            self.metrics = GpuMetrics::default();
        }
    }

    #[cfg(windows)]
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
