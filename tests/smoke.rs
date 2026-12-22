//! Headless integration smoke test for the shared core and simulation plugin graph.

use bekratos_city::{core::CorePlugin, simulation::SimulationPlugin};
use bevy::{MinimalPlugins, app::App};

#[test]
fn simulation_boots_headless() {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, CorePlugin, SimulationPlugin));
    app.update();
}
