//! Owns the fixed-tick clock and the application-level ordering of simulation phases.

use bekratos_sim::schedule::PROVISIONAL_SIMULATION_HZ;
use bevy::app::FixedUpdate;
use bevy::prelude::{App, Fixed, Plugin, Time};
use bevy_ecs::schedule::IntoScheduleConfigs;

pub use bekratos_sim::schedule::SimulationSet;

pub(super) struct SchedulePlugin;

impl Plugin for SchedulePlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Time::<Fixed>::from_hz(PROVISIONAL_SIMULATION_HZ))
            .configure_sets(
                FixedUpdate,
                (
                    SimulationSet::ApplyCommands,
                    SimulationSet::Advance,
                    SimulationSet::Publish,
                )
                    .chain(),
            );
    }
}
