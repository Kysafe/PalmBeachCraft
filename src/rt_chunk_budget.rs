use bevy::render::renderer::RenderAdapter;
use std::time::{Duration, Instant};

const INITIAL_RADIUS: i32 = 8;
const SAMPLE_INTERVAL: Duration = Duration::from_millis(250);
const EVICTION_INTERVAL: Duration = Duration::from_secs(2);
const RECOVERY_INTERVAL: Duration = Duration::from_secs(15);
const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy)]
struct HeapUsage {
    used: u64,
    budget: u64,
}

impl HeapUsage {
    fn above(self, percent: u64, headroom: u64) -> bool {
        self.used >= self.budget * percent / 100 || self.budget.saturating_sub(self.used) < headroom
    }
}

#[derive(Default)]
pub(crate) struct RtChunkBudget {
    current: Option<i32>,
    last_sample: Option<Instant>,
    last_eviction: Option<Instant>,
    last_growth: Option<Instant>,
    memory: Option<HeapUsage>,
    budget_supported: Option<bool>,
}

impl RtChunkBudget {
    pub(crate) fn update(
        &mut self,
        requested: i32,
        loaded_radius: Option<i32>,
        adapter: Option<&RenderAdapter>,
    ) -> (i32, bool) {
        let now = Instant::now();
        if self
            .last_sample
            .is_none_or(|last| now - last >= SAMPLE_INTERVAL)
        {
            self.last_sample = Some(now);
            self.memory =
                adapter.and_then(|adapter| device_local_usage(adapter, &mut self.budget_supported));
            self.adjust(requested, loaded_radius, now);
        }
        let radius = self.current.unwrap_or(INITIAL_RADIUS).min(requested);
        self.current = Some(radius);
        let pause_uploads = self
            .memory
            .is_some_and(|memory| memory.above(90, 384 * MIB));
        (radius, pause_uploads)
    }

    fn adjust(&mut self, requested: i32, loaded_radius: Option<i32>, now: Instant) {
        let mut radius = self.current.unwrap_or(INITIAL_RADIUS).min(requested);
        if let Some(memory) = self.memory {
            if memory.above(82, 768 * MIB) {
                if radius > 2
                    && self
                        .last_eviction
                        .is_none_or(|last| now - last >= EVICTION_INTERVAL)
                {
                    let reduced = (radius - if memory.above(90, 384 * MIB) { 3 } else { 2 }).max(2);
                    bevy::log::info!(
                        "Solari VRAM budget: {} / {} MiB, reducing chunk radius from {radius} to {reduced}",
                        memory.used / MIB, memory.budget / MIB,
                    );
                    radius = reduced;
                    self.last_eviction = Some(now);
                }
            } else if radius < requested
                && loaded_radius == Some(radius)
                && !memory.above(68, 1536 * MIB)
                && self
                    .last_growth
                    .is_none_or(|last| now - last >= Duration::from_secs(1))
                && self
                    .last_eviction
                    .is_none_or(|last| now - last >= RECOVERY_INTERVAL)
            {
                radius += 1;
                self.last_growth = Some(now);
            }
        } else {
            radius = radius.min(INITIAL_RADIUS);
        }
        self.current = Some(radius);
    }
}

#[cfg(target_os = "windows")]
fn device_local_usage(adapter: &RenderAdapter, supported: &mut Option<bool>) -> Option<HeapUsage> {
    use ash::vk;
    if *supported == Some(false) {
        return None;
    }
    // SAFETY: The HAL guard keeps the adapter alive. These Vulkan queries only
    // read properties of its physical device and write to our local structs.
    unsafe {
        let adapter = adapter.as_hal::<wgpu::hal::api::Vulkan>()?;
        let shared = adapter.shared_instance();
        let instance = shared.raw_instance();
        let physical_device = adapter.raw_physical_device();
        if supported.is_none() {
            let extensions = instance
                .enumerate_device_extension_properties(physical_device)
                .ok()?;
            *supported = Some(
                shared.instance_api_version() >= vk::API_VERSION_1_1
                    && extensions.iter().any(|extension| {
                        extension.extension_name_as_c_str() == Ok(ash::ext::memory_budget::NAME)
                    }),
            );
        }
        if *supported != Some(true) {
            return None;
        }
        let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let mut properties = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
        instance.get_physical_device_memory_properties2(physical_device, &mut properties);
        let properties = properties.memory_properties;
        let (heap, _) = properties.memory_heaps[..properties.memory_heap_count as usize]
            .iter()
            .enumerate()
            .filter(|(_, heap)| heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
            .max_by_key(|(_, heap)| heap.size)?;
        (budget.heap_budget[heap] > 0).then_some(HeapUsage {
            used: budget.heap_usage[heap],
            budget: budget.heap_budget[heap],
        })
    }
}

#[cfg(not(target_os = "windows"))]
fn device_local_usage(_: &RenderAdapter, _: &mut Option<bool>) -> Option<HeapUsage> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_grows_only_after_streaming_catches_up_and_shrinks_under_pressure() {
        let now = Instant::now();
        let mut guard = RtChunkBudget::default();
        guard.adjust(32, None, now);
        assert_eq!(guard.current, Some(8));

        guard.memory = Some(HeapUsage {
            used: 4000 * MIB,
            budget: 10000 * MIB,
        });
        guard.adjust(32, None, now);
        assert_eq!(guard.current, Some(8));
        guard.adjust(32, Some(8), now);
        assert_eq!(guard.current, Some(9));

        guard.memory.as_mut().unwrap().used = 9200 * MIB;
        guard.adjust(32, Some(9), now + SAMPLE_INTERVAL);
        assert_eq!(guard.current, Some(6));
        guard.memory.as_mut().unwrap().used = 4000 * MIB;
        guard.adjust(32, Some(6), now + Duration::from_secs(3));
        assert_eq!(guard.current, Some(6));
        guard.adjust(32, Some(6), now + Duration::from_secs(16));
        assert_eq!(guard.current, Some(7));
    }
}
