//! Stable labels for the phases of one authoritative simulation tick.

use bevy_ecs::schedule::SystemSet;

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
