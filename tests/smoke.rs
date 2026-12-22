//! Headless integration tests for the shared core and fixed-tick simulation schedule.

use bekratos_city::{
    core::{CorePlugin, schedule::SimulationSet},
    simulation::SimulationPlugin,
};
use bevy::{app::FixedUpdate, prelude::*};
use bevy_ecs::schedule::{IntoScheduleConfigs, LogLevel, ScheduleBuildSettings};

#[derive(Resource, Default)]
struct TickTrace(Vec<&'static str>);

fn apply_commands(mut trace: ResMut<TickTrace>) {
    trace.0.push("apply");
}

fn advance_state(mut trace: ResMut<TickTrace>) {
    trace.0.push("advance");
}

fn publish_outcomes(mut trace: ResMut<TickTrace>) {
    trace.0.push("publish");
}

#[test]
fn simulation_boots_headless_and_runs_fixed_phases_in_order() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, CorePlugin, SimulationPlugin));
    app.init_resource::<TickTrace>();
    app.add_systems(
        FixedUpdate,
        (
            apply_commands.in_set(SimulationSet::ApplyCommands),
            advance_state.in_set(SimulationSet::Advance),
            publish_outcomes.in_set(SimulationSet::Publish),
        ),
    );
    app.edit_schedule(FixedUpdate, |schedule| {
        schedule.set_build_settings(ScheduleBuildSettings {
            ambiguity_detection: LogLevel::Error,
            ..Default::default()
        });
    });

    app.world_mut().run_schedule(FixedUpdate);

    let trace = app.world().resource::<TickTrace>();
    assert_eq!(trace.0.as_slice(), &["apply", "advance", "publish"]);
}
