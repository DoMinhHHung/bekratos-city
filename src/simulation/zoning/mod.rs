//! Zoning domain: land-use categories, zoning rules, and zone state.
//! Zoning decisions are simulation data and never depend on zone rendering.

use bevy::prelude::{App, Plugin};

pub(super) struct ZoningPlugin;

impl Plugin for ZoningPlugin {
    fn build(&self, _app: &mut App) {}
}
