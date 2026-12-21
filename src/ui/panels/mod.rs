//! Information and management panels for buildings, services, economy, and city policies.
//! Panels are views over simulation state and must not become a second source of truth.

use bevy::prelude::{App, Plugin};

pub(super) struct PanelsPlugin;

impl Plugin for PanelsPlugin {
    fn build(&self, _app: &mut App) {}
}
