//! Game-clock ownership, simulation tick policy, and speed/pause controls.
//! This plugin remains empty until the foundation milestone defines game-time behavior.

use bevy::prelude::{App, Plugin};

pub(super) struct GameTimePlugin;

impl Plugin for GameTimePlugin {
    fn build(&self, _app: &mut App) {}
}
