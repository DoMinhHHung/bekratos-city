//! Presentation layer: rendering, visual entities, and visual-only effects.
//! Reads simulation state and produces visuals; it must not become the source of city rules.

use bevy::prelude::{App, Plugin};

mod building_mesh;
mod citizen_visual;
pub(crate) mod effects;
mod road_mesh;

/// Registers all rendering and visual projection plugins.
pub(crate) struct PresentationPlugin;

impl Plugin for PresentationPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            road_mesh::RoadMeshPlugin,
            building_mesh::BuildingMeshPlugin,
            citizen_visual::CitizenVisualPlugin,
            effects::EffectsPlugin,
        ));
    }
}
