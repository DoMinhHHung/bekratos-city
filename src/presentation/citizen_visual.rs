//! Maps citizen simulation state to visual entities, animation, and LOD representations.
//! Visual entities are disposable projections and must never be persisted as citizen authority.

use bevy::prelude::{App, Plugin};

pub(super) struct CitizenVisualPlugin;

impl Plugin for CitizenVisualPlugin {
    fn build(&self, _app: &mut App) {}
}
