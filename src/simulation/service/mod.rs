//! Public services: police, fire, health, education, and emergency response.
//! Service capacity, coverage, and effectiveness are owned by this simulation domain.

use bevy::prelude::{App, Plugin};

pub(super) struct ServicePlugin;

impl Plugin for ServicePlugin {
    fn build(&self, _app: &mut App) {}
}
