//! Application composition root.
//! Creates the Bevy App, installs engine defaults, and registers the top-level project plugins.

use bevy::prelude::{App, DefaultPlugins};

use crate::{
    core::CorePlugin, presentation::PresentationPlugin, simulation::SimulationPlugin,
    ui::UiPlugin,
};

pub(crate) fn run() {
    App::new()
        .add_plugins(DefaultPlugins)
        .add_plugins((CorePlugin, SimulationPlugin, PresentationPlugin, UiPlugin))
        .run();
}
