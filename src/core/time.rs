//! Game-time controls for pausing and changing simulation speed.
//! Pause state is owned by bekratos-sim through SimulationRunning; the game/UI layer writes it.
//! Do not pause Time<Virtual>: FixedUpdate must keep running for command handling while paused.
//! Use Time<Virtual>::set_relative_speed for 2x/3x speed control.
//! Fixed-tick timing and ordered simulation phases remain owned by bekratos-sim.

use bevy::prelude::{App, Plugin};

pub(super) struct GameTimePlugin;

impl Plugin for GameTimePlugin {
    fn build(&self, _app: &mut App) {}
}
