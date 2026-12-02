//! Opt-in schedule boundary probes. Enabled only by PBC_CPU_PROFILE=1.
//! Render set brackets add profiling barriers: compare with an unprofiled run.
use bevy::{
    app::{MainScheduleOrder, SubApp},
    ecs::schedule::ScheduleLabel,
    prelude::*,
    render::{Render, RenderApp, RenderScheduleOrder, RenderSystems},
};
use std::time::Instant;

pub struct FrameProfilePlugin;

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
