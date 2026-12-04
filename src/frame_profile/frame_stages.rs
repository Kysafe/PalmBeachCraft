use bevy::{
    app::MainScheduleOrder,
    ecs::schedule::{ScheduleLabel, SingleThreadedExecutor, SystemSet},
    prelude::*,
    render::{pipelined_rendering::RenderExtractApp, ExtractSchedule, Render, RenderApp},
};

#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct ProfileMain;

#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct ProfileRender;

#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct ProfilePhase(&'static str, bool);

fn wrap_main_phase(app: &mut App, label: impl ScheduleLabel, name: &'static str) {
    let label = label.intern();
    let before = ProfilePhase(name, false);
    let after = ProfilePhase(name, true);
    {
        let mut order = app.world_mut().resource_mut::<MainScheduleOrder>();
        let Some(index) = order.labels.iter().position(|&value| value == label) else {
            return;
        };
        order.labels.insert(index + 1, after.intern());
        order.labels.insert(index, before.intern());
    }
    app.add_systems(before, |mut timer: ResMut<super::Timer<11>>| {
        timer.0 = Some(std::time::Instant::now());
    });
    app.add_systems(after, super::end::<11>(name));
}

fn bracket_post<const ID: usize>(app: &mut App, set: impl SystemSet + Clone, name: &'static str) {
    app.init_resource::<super::Timer<ID>>().add_systems(
        PostUpdate,
        (
            super::begin::<ID>.before(set.clone()),
            super::end::<ID>(name).after(set).after(super::begin::<ID>),
        ),
    );
}

pub(super) fn install(app: &mut App) {
    let main = &mut app.sub_apps_mut().main;
    if let Some(schedule) = main.update_schedule {
        let mut last_frame = None::<std::time::Instant>;
        main.add_systems(ProfileMain, move |world: &mut World| {
            let now = std::time::Instant::now();
            if let Some(last) = last_frame.replace(now) {
                crate::cpu_profile::record("stage.interval", (now - last).as_secs_f64() * 1000.0);
            }
            let _span = crate::cpu_profile::span("stage.main");
            world.run_schedule(schedule);
        });
        main.update_schedule = Some(ProfileMain.intern());
    }

    let executor = std::env::var("PBC_PROFILE_SINGLE_EXECUTOR").unwrap_or_default();
    if executor == "main" || executor == "all" {
        let labels = app.world().resource::<MainScheduleOrder>().labels.clone();
        for label in labels {
            if let Some(schedule) = app.get_schedule_mut(label) {
                schedule.set_executor(SingleThreadedExecutor::new());
            }
        }
    }
    app.init_resource::<super::Timer<11>>();
    wrap_main_phase(app, First, "stage.first");
    wrap_main_phase(app, PreUpdate, "stage.pre_update");
    wrap_main_phase(app, RunFixedMainLoop, "stage.fixed");
    wrap_main_phase(app, Update, "stage.update");
    wrap_main_phase(app, PostUpdate, "stage.post_update");
    wrap_main_phase(app, Last, "stage.last");

    if std::env::var("PBC_PROFILE_POST_SETS").as_deref() == Ok("1") {
        use bevy::{
            a11y::AccessibilitySystems,
            camera::{visibility::VisibilitySystems, CameraUpdateSystems},
            transform::TransformSystems,
            ui::{AccessibilityUiSystems, UiSystems},
        };
        bracket_post::<12>(app, UiSystems::Layout, "stage.ui_layout");
        bracket_post::<13>(app, UiSystems::Stack, "stage.ui_stack");
        bracket_post::<14>(app, UiSystems::Content, "stage.ui_content");
        bracket_post::<15>(app, TransformSystems::Propagate, "stage.transforms");
        bracket_post::<16>(app, VisibilitySystems::CheckVisibility, "stage.visibility");
        bracket_post::<17>(app, CameraUpdateSystems, "stage.camera_update");
        bracket_post::<18>(app, AccessibilityUiSystems, "stage.accessibility_ui");
        bracket_post::<19>(app, AccessibilitySystems::Update, "stage.accessibility_os");
    }

    if let Some(extract_app) = app.get_sub_app_mut(RenderExtractApp) {
        if let Some(mut extract) = extract_app.take_extract() {
            extract_app.set_extract(move |main, render| {
                let _span = crate::cpu_profile::span("stage.render_handoff");
                extract(main, render);
            });
        }
    }
    if let Some(render) = app.get_sub_app_mut(RenderApp) {
        if let Some(mut extract) = render.take_extract() {
            render.set_extract(move |main, render| {
                let _span = crate::cpu_profile::span("stage.extract");
                extract(main, render);
            });
        }
        if let Some(schedule) = render.update_schedule {
            render.add_systems(ProfileRender, move |world: &mut World| {
                let _span = crate::cpu_profile::span("stage.render");
                world.run_schedule(schedule);
            });
            render.update_schedule = Some(ProfileRender.intern());
        }
        if executor == "render" || executor == "all" {
            for label in [Render.intern(), ExtractSchedule.intern()] {
                if let Some(schedule) = render.get_schedule_mut(label) {
                    schedule.set_executor(SingleThreadedExecutor::new());
                }
            }
        }
    }
}
