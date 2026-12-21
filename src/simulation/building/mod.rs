//! Building domain: building lifecycle, occupancy, attributes, and construction rules.
//! Building definitions will be loaded from versioned data assets in a later milestone.

use bevy::prelude::{App, Plugin};

pub(super) struct BuildingPlugin;

impl Plugin for BuildingPlugin {
    fn build(&self, _app: &mut App) {}
}
