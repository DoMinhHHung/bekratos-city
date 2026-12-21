//! User interface and player interaction layer.
//! UI emits intent/commands and displays state; it does not own or mutate simulation authority.

use bevy::prelude::{App, Plugin};

mod hud;
pub(crate) mod panels;
pub(crate) mod tools;

/// Registers the HUD, player tools, and information panels.
pub(crate) struct UiPlugin;

impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((hud::HudPlugin, tools::ToolsPlugin, panels::PanelsPlugin));
    }
}
