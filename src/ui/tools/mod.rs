//! Interactive editing tools such as roads, zoning, selection, and bulldozing.
//! Tools translate pointer/keyboard input into domain commands; validation belongs to simulation.

use bevy::prelude::{App, Plugin};

pub(super) struct ToolsPlugin;

impl Plugin for ToolsPlugin {
    fn build(&self, _app: &mut App) {}
}
