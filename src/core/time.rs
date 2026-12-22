//! Game-clock ownership, simulation tick policy, and speed/pause controls.
//! The initial game-time policy belongs to Milestone 1 and is defined before road implementation.
//! This plugin remains empty during the repository foundation milestone.

use bevy::prelude::{App, Plugin};

pub(super) struct GameTimePlugin;

impl Plugin for GameTimePlugin {
    fn build(&self, _app: &mut App) {}
}
