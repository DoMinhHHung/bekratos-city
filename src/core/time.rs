//! Game-time controls for pausing and changing simulation speed.
//! Fixed-tick timing and ordered simulation phases are owned by bekratos-sim.
//! This plugin remains empty until M1 implements the pause/speed controls.

use bevy::prelude::{App, Plugin};

pub(super) struct GameTimePlugin;

impl Plugin for GameTimePlugin {
    fn build(&self, _app: &mut App) {}
}
