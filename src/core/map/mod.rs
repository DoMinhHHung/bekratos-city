//! Shared map primitives and spatial partitioning.
//! Coordinates, tiles, and chunks are foundational data types; domain rules stay in simulation.

use bevy::prelude::{App, Plugin};

pub(crate) mod chunk;
pub(crate) mod coordinate;
pub(crate) mod tile;

pub(super) struct MapPlugin;

impl Plugin for MapPlugin {
    fn build(&self, _app: &mut App) {}
}
