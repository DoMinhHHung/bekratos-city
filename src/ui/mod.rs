//! User interface and player interaction layer.
//! UI emits intent/commands and displays state; it does not own or mutate simulation authority.

use bevy::prelude::{App, Plugin, World};

mod hud;
pub(crate) mod panels;
pub(crate) mod tools;

pub(crate) fn cancel_tool_interaction_after_load(world: &mut World) {
    tools::cancel_interaction_after_load(world);
}

/// Registers the HUD, player tools, and information panels.
pub struct UiPlugin;

impl Plugin for UiPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((hud::HudPlugin, tools::ToolsPlugin, panels::PanelsPlugin));
    }
}
