//! Traffic domain: traffic demand, routing state, and road-network flow simulation.
//! Traffic rules consume simulation road data and publish outcomes through explicit contracts.

use bevy::prelude::{App, Plugin};

pub(super) struct TrafficPlugin;

impl Plugin for TrafficPlugin {
    fn build(&self, _app: &mut App) {}
}
