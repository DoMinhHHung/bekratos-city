//! Road network domain: road data, topology, connectivity, and road editing rules.
//! Road geometry is authoritative simulation data; mesh generation belongs to presentation.

use bevy::prelude::{App, Plugin};

pub(super) struct RoadPlugin;

impl Plugin for RoadPlugin {
    fn build(&self, _app: &mut App) {}
}
