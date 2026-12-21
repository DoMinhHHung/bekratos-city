//! Converts building simulation records into renderable building representations.
//! Building dimensions and rules remain in simulation; this module owns mesh presentation.

use bevy::prelude::{App, Plugin};

pub(super) struct BuildingMeshPlugin;

impl Plugin for BuildingMeshPlugin {
    fn build(&self, _app: &mut App) {}
}
