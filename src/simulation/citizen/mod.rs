//! Citizen domain: population records, needs, households, and citizen lifecycle.
//! Citizen state is independent from visual entities and animation.

use bevy::prelude::{App, Plugin};

pub(super) struct CitizenPlugin;

impl Plugin for CitizenPlugin {
    fn build(&self, _app: &mut App) {}
}
