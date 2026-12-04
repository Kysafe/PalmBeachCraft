//! Opt-in schedule boundary probes. Enabled only by PBC_CPU_PROFILE=1.
//! Render set brackets are separately opt-in: they add scheduling barriers.
use bevy::{
    app::{MainScheduleOrder, SubApp},
    ecs::schedule::ScheduleLabel,
    prelude::*,
    render::{Render, RenderApp, RenderScheduleOrder, RenderSystems},
};
use std::time::Instant;

pub struct FrameProfilePlugin;

pub fn log_plugin() -> bevy::log::LogPlugin {
    #[cfg(feature = "frame_profile")]
    if render_split::enabled() {
        return render_split::log_plugin();
    }
    bevy::log::LogPlugin::default()
}

#[cfg(feature = "frame_profile")]
mod render_split;

#[cfg(feature = "frame_profile")]
mod frame_stages;

pub fn configure_comparison(app: &mut App) {
    #[cfg(feature = "frame_profile")]
    if render_split::enabled() && std::env::var("PBC_PROFILE_CLEAR_WEATHER").as_deref() == Ok("1") {
        app.world_mut()
            .resource_mut::<crate::weather::WeatherState>()
            .set_frozen_clear(true);
    }
    #[cfg(not(feature = "frame_profile"))]
    let _ = app;
}

#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct BeforePost;
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct AfterPost;
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct BeforeRender;
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct AfterRender;

#[derive(Resource, Default)]
struct Timer<const ID: usize>(Option<Instant>);

fn begin<const ID: usize>(mut timer: ResMut<Timer<ID>>) {
    timer.0 = Some(Instant::now());
}

fn end<const ID: usize>(name: &'static str) -> impl FnMut(ResMut<Timer<ID>>) {
    move |mut timer: ResMut<Timer<ID>>| {
        if let Some(start) = timer.0.take() {
            crate::cpu_profile::record(name, start.elapsed().as_secs_f64() * 1000.0);
        }
    }
}

fn bracket<const ID: usize>(app: &mut SubApp, set: RenderSystems, name: &'static str) {
    app.init_resource::<Timer<ID>>().add_systems(
        Render,
        (
            begin::<ID>.before(set.clone()),
            end::<ID>(name).after(set).after(begin::<ID>),
        ),
    );
}

impl Plugin for FrameProfilePlugin {
    fn build(&self, app: &mut App) {
        if !crate::cpu_profile::enabled() {
            return;
        }
        app.add_systems(Last, log_sync_audit);
        #[cfg(feature = "frame_profile")]
        if render_split::enabled() {
            render_split::install(app);
            frame_stages::install(app);
        }
        // Do not serialize render sets merely by enabling ordinary CPU profiling.
        // This matters when diagnosing missing CPU/GPU overlap.
        if std::env::var("PBC_PROFILE_RENDER_BARRIERS").as_deref() != Ok("1") {
            crate::cpu_profile::write_line("[sync-audit] Render schedule barriers OFF. Set PBC_PROFILE_RENDER_BARRIERS=1 only for a separate bracketed comparison.");
            return;
        }
        {
            let mut order = app.world_mut().resource_mut::<MainScheduleOrder>();
            order.insert_before(PostUpdate, BeforePost);
            order.insert_after(PostUpdate, AfterPost);
        }
        app.init_resource::<Timer<0>>()
            .add_systems(BeforePost, begin::<0>)
            .add_systems(AfterPost, end::<0>("schedule.PostUpdate"));

        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        {
            let mut order = render.world_mut().resource_mut::<RenderScheduleOrder>();
            order.insert_before(Render, BeforeRender);
            order.insert_after(Render, AfterRender);
        }
        render
            .init_resource::<Timer<1>>()
            .add_systems(BeforeRender, begin::<1>)
            .add_systems(AfterRender, end::<1>("schedule.Render"));

        bracket::<2>(
            render,
            RenderSystems::ExtractCommands,
            "render.ExtractCommands",
        );
        bracket::<3>(render, RenderSystems::PrepareAssets, "render.PrepareAssets");
        bracket::<4>(render, RenderSystems::PrepareMeshes, "render.PrepareMeshes");
        bracket::<5>(
            render,
            RenderSystems::PrepareViews,
            "render.PrepareViews_includes_acquire",
        );
        bracket::<6>(render, RenderSystems::Queue, "render.Queue");
        bracket::<7>(render, RenderSystems::PhaseSort, "render.PhaseSort");
        bracket::<8>(render, RenderSystems::Prepare, "render.Prepare");
        bracket::<9>(
            render,
            RenderSystems::Render,
            "render.Render_includes_submit_present",
        );
        bracket::<10>(render, RenderSystems::Cleanup, "render.Cleanup");
        crate::cpu_profile::write_line("[cpu-profile] Schedule probes enabled: wall-clock windows, not GPU timestamps. Render probes add barriers; acquire/present are included, not measured separately. ExtractCommands is NOT ExtractSchedule.");
    }
}

/// Low-frequency diagnostics without introducing any new render-set ordering.
fn log_sync_audit(
    diagnostics: Res<bevy::diagnostic::DiagnosticsStore>,
    settings: Res<crate::RuntimeSettings>,
    mut last: Local<Option<Instant>>,
) {
    let now = Instant::now();
    if last.is_some_and(|t| now.duration_since(t).as_secs_f32() < 2.0) { return; }
    *last = Some(now);
    crate::cpu_profile::write_line(&format!(
        "[sync-audit] engine={} frame_limit={} fsr_mode={} fsr_version={} backend={}; GPU scopes below may overlap, are delayed and are NOT total GPU frame duration",
        settings.0.render_engine, settings.0.frame_limit_label(), settings.0.fsr_mode,
        settings.0.fsr_version, crate::render_engine::fsr::active_backend_label()
    ));
    let mut entries: Vec<_> = diagnostics.iter().filter(|d| {
        let p = d.path().as_str();
        p.starts_with("render/") && p.ends_with("/elapsed_gpu")
    }).collect();
    entries.sort_by(|a, b| a.path().as_str().cmp(b.path().as_str()));
    for d in entries {
        crate::cpu_profile::write_line(&format!(
            "[gpu-scope] path={} latest_ms={:?} smoothed_ms={:?}",
            d.path().as_str(), d.value(), d.smoothed()
        ));
    }
}
