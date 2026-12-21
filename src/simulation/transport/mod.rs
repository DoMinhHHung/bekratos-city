//! City transport: public transport services, schedules, and passenger movement.
//! Transport operations consume simulation state and do not own vehicle rendering.

use bevy::prelude::{App, Plugin};

pub(super) struct TransportPlugin;

impl Plugin for TransportPlugin {
    fn build(&self, _app: &mut App) {}
}
