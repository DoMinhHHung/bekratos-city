//! Presentation layer: rendering, visual entities, and visual-only effects.
//! Reads simulation state and produces visuals; it must not become the source of city rules.

use bevy::prelude::{App, Plugin};

mod building_mesh;
mod camera;
mod cell_visual;
mod citizen_visual;
pub(crate) mod effects;
mod facility_visual;
mod road_mesh;
pub(crate) mod service_overlay;
mod traffic_overlay;

/// Registers all rendering and visual projection plugins.
pub struct PresentationPlugin;

impl Plugin for PresentationPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            camera::CameraPlugin,
            road_mesh::RoadMeshPlugin,
            building_mesh::BuildingMeshPlugin,
            cell_visual::CellVisualPlugin,
            citizen_visual::CitizenVisualPlugin,
            effects::EffectsPlugin,
            facility_visual::FacilityVisualPlugin,
            service_overlay::ServiceOverlayPlugin,
            traffic_overlay::TrafficOverlayPlugin,
        ));
    }
}
