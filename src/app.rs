//! Application composition root.

use bevy::prelude::*;

use crate::{
    core::CorePlugin, presentation::PresentationPlugin, simulation::SimulationPlugin, ui::UiPlugin,
};

/// Builds and runs the game, returning Bevy's exit status.
pub fn run() -> AppExit {
    let catalog =
        crate::simulation::building::parse_catalog(include_str!("../assets/buildings/catalog.ron"))
            .unwrap_or_else(|error| panic!("failed to load assets/buildings/catalog.ron: {error}"));

    App::new()
        .insert_resource(catalog)
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Bekratos City".into(),
                fit_canvas_to_parent: true,
                ..default()
            }),
            ..default()
        }))
        .add_plugins((CorePlugin, SimulationPlugin, PresentationPlugin, UiPlugin))
        .run()
}
