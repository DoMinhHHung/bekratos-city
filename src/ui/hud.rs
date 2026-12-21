//! Heads-up display: city status, time controls, and high-level feedback.
//! HUD widgets present state and dispatch user intent through explicit interfaces.

use bevy::prelude::{App, Plugin};

pub(super) struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, _app: &mut App) {}
}
