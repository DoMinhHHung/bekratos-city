//! Stable labels and scheduling for one authoritative simulation tick.

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::schedule::{IntoScheduleConfigs, SystemSet};
use bevy_time::{Fixed, Time};

/// Provisional simulation tick rate. The project owner must confirm this value before M1 locks
/// the simulation-time policy; road implementation must not assume 10 Hz is final.
pub const PROVISIONAL_SIMULATION_HZ: f64 = 10.0;

/// Ordered phases of one fixed simulation tick.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimulationSet {
    /// Validate and apply requested changes.
    ApplyCommands,
    /// Advance authoritative domain state.
    Advance,
    /// Publish committed outcomes to downstream systems.
    Publish,
}

pub(crate) struct SchedulePlugin;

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
