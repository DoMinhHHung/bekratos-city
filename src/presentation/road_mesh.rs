//! Converts simulation road geometry into renderable meshes and visual materials.
//! This module owns the visual projection only, never road topology or validation.

use bevy::prelude::{App, Plugin};

pub(super) struct RoadMeshPlugin;

impl Plugin for RoadMeshPlugin {
    fn build(&self, _app: &mut App) {}
}
