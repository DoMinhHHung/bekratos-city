use bekratos_sim::{SimulationPlugin, schedule::SimulationSet};
use bevy_app::{App, FixedUpdate};
use bevy_ecs::{
    resource::Resource,
    schedule::{IntoScheduleConfigs, LogLevel, ScheduleBuildSettings},
    system::ResMut,
};

#[derive(Resource, Default)]
struct Trace(Vec<u8>);

fn apply(mut trace: ResMut<Trace>) {
    trace.0.push(1);
}

fn publish(mut trace: ResMut<Trace>) {
    trace.0.push(2);
}

#[test]
fn simulation_plugin_alone_orders_phases() {
    let mut app = App::new();
    app.add_plugins(SimulationPlugin).init_resource::<Trace>();
    app.add_systems(
        FixedUpdate,
        (
            publish.in_set(SimulationSet::Publish),
            apply.in_set(SimulationSet::ApplyCommands),
        ),
    );
    app.edit_schedule(FixedUpdate, |schedule| {
        schedule.set_build_settings(ScheduleBuildSettings {
            ambiguity_detection: LogLevel::Error,
            ..Default::default()
        });
    });

    app.world_mut().run_schedule(FixedUpdate);

    assert_eq!(app.world().resource::<Trace>().0, [1, 2]);
}
