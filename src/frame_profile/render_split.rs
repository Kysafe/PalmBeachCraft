use bevy::{
    log::{BoxedLayer, LogPlugin},
    prelude::*,
    render::{
        renderer::{render_system, RenderGraph, RenderGraphSystems},
        Render, RenderApp,
    },
};
use std::{
    cell::Cell,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
    time::Instant,
};
use tracing::{span::Id, Metadata, Subscriber};
use tracing_subscriber::{
    filter::filter_fn,
    layer::{Context, Layer},
    registry::LookupSpan,
};

static SUBMIT_NS: AtomicU64 = AtomicU64::new(0);
static PRESENT_NS: AtomicU64 = AtomicU64::new(0);
static ACQUIRE_NS: AtomicU64 = AtomicU64::new(0);
static VK_ACQUIRE_NS: AtomicU64 = AtomicU64::new(0);
static SUBMISSION_WAIT_NS: AtomicU64 = AtomicU64::new(0);
static ACQUIRE_FENCE_NS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static IN_ACQUIRE: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn enabled() -> bool {
    crate::cpu_profile::enabled() && std::env::var("PBC_PROFILE_RENDER_SPLIT").as_deref() == Ok("1")
}

fn counter(meta: &Metadata<'_>) -> Option<&'static AtomicU64> {
    if meta.target().starts_with("wgpu_hal::vulkan") {
        return match meta.name() {
            "vkAcquireNextImageKHR" => Some(&VK_ACQUIRE_NS),
            "Device::wait" => Some(&SUBMISSION_WAIT_NS),
            "vkWaitForFences/swapchain_acquire" => Some(&ACQUIRE_FENCE_NS),
            _ => None,
        };
    }
    if !meta.target().starts_with("wgpu_core::") {
        return None;
    }
    match meta.name() {
        "Queue::submit" => Some(&SUBMIT_NS),
        "Queue::present" => Some(&PRESENT_NS),
        "Surface::get_current_texture" => Some(&ACQUIRE_NS),
        _ => None,
    }
}

struct WgpuCalls;

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for WgpuCalls {
    fn on_enter(&self, id: &Id, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id) {
            if span.name() == "Surface::get_current_texture" {
                IN_ACQUIRE.set(true);
            }
            span.extensions_mut().replace(Instant::now());
        }
    }

    fn on_exit(&self, id: &Id, ctx: Context<'_, S>) {
        if let Some(span) = ctx.span(id) {
            let inside_acquire = IN_ACQUIRE.get();
            if span.name() == "Surface::get_current_texture" {
                IN_ACQUIRE.set(false);
            } else if span.name() == "Device::wait" && !inside_acquire {
                return;
            }
            if let Some(start) = span.extensions_mut().remove::<Instant>() {
                if let Some(counter) = counter(span.metadata()) {
                    counter.fetch_add(start.elapsed().as_nanos() as u64, Relaxed);
                }
            }
        }
    }
}

fn log_layer(_: &mut App) -> Option<BoxedLayer> {
    Some(Box::new(WgpuCalls.with_filter(filter_fn(|meta| {
        meta.is_span() && counter(meta).is_some()
    }))))
}

pub(super) fn log_plugin() -> LogPlugin {
    LogPlugin {
        filter: format!(
            "{}wgpu_core::device::queue[Queue::submit]=info,wgpu_core::present[Queue::present]=info,wgpu_core::present[Surface::get_current_texture]=info,wgpu_hal::vulkan[vkAcquireNextImageKHR]=info,wgpu_hal::vulkan[Device::wait]=info,wgpu_hal::vulkan[vkWaitForFences/swapchain_acquire]=info",
            bevy::log::DEFAULT_FILTER
        ),
        custom_layer: log_layer,
        ..default()
    }
}

#[derive(Resource, Default)]
struct FrameSplit {
    start: Option<Instant>,
    encode_ns: u64,
    submit_start: u64,
    present_start: u64,
    previous_acquire: u64,
    previous_vk_acquire: u64,
    previous_submission_wait: u64,
    previous_acquire_fence: u64,
}

fn take_elapsed_ns(counter: &AtomicU64, previous: &mut u64) -> u64 {
    let now = counter.load(Relaxed);
    now - std::mem::replace(previous, now)
}

fn start(world: &mut World) {
    let mut frame = world.resource_mut::<FrameSplit>();
    frame.start = Some(Instant::now());
    frame.submit_start = SUBMIT_NS.load(Relaxed);
    frame.present_start = PRESENT_NS.load(Relaxed);
}

fn mark_encoded(world: &mut World) {
    let mut frame = world.resource_mut::<FrameSplit>();
    if let Some(start) = frame.start {
        let nested_submits = SUBMIT_NS.load(Relaxed) - frame.submit_start;
        frame.encode_ns = (start.elapsed().as_nanos() as u64).saturating_sub(nested_submits);
    }
}

fn finish(world: &mut World) {
    let mut frame = world.resource_mut::<FrameSplit>();
    let Some(start) = frame.start.take() else {
        return;
    };
    let total_ns = start.elapsed().as_nanos() as u64;
    let submit_ns = SUBMIT_NS.load(Relaxed) - frame.submit_start;
    let present_ns = PRESENT_NS.load(Relaxed) - frame.present_start;
    let acquire_ns = take_elapsed_ns(&ACQUIRE_NS, &mut frame.previous_acquire);
    let vk_acquire_ns = take_elapsed_ns(&VK_ACQUIRE_NS, &mut frame.previous_vk_acquire);
    let submission_wait_ns =
        take_elapsed_ns(&SUBMISSION_WAIT_NS, &mut frame.previous_submission_wait);
    let acquire_fence_ns = take_elapsed_ns(&ACQUIRE_FENCE_NS, &mut frame.previous_acquire_fence);
    let other_ns = total_ns.saturating_sub(frame.encode_ns + submit_ns + present_ns);
    for (name, ns) in [
        ("split.encode", frame.encode_ns),
        ("split.submit", submit_ns),
        ("split.present", present_ns),
        ("split.other", other_ns),
        ("split.total", total_ns),
        ("split.acquire_outside_total", acquire_ns),
        ("split.vk_acquire_inside_acquire", vk_acquire_ns),
        ("split.submission_wait_inside_acquire", submission_wait_ns),
    ] {
        crate::cpu_profile::record(name, ns as f64 / 1e6);
    }
    if frame.previous_acquire_fence != 0 {
        crate::cpu_profile::record("split.windows_acquire_fence", acquire_fence_ns as f64 / 1e6);
    }
}

pub(super) fn install(app: &mut App) {
    let Some(render) = app.get_sub_app_mut(RenderApp) else {
        return;
    };
    render
        .init_resource::<FrameSplit>()
        .add_systems(
            RenderGraph,
            (
                start
                    .before(RenderGraphSystems::Begin)
                    .before(RenderGraphSystems::Render),
                mark_encoded
                    .after(RenderGraphSystems::Render)
                    .before(RenderGraphSystems::Submit),
            ),
        )
        .add_systems(
            Render,
            finish
                .after(render_system)
                .before(bevy::render::RenderSystems::Cleanup),
        );
}
