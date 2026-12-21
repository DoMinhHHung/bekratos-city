//! Save/load boundaries and serialization orchestration.
//! This layer owns persistence contracts, not the domain rules that produce simulation state.

use bevy::prelude::{App, Plugin};

pub(super) struct SavePlugin;

impl Plugin for SavePlugin {
    fn build(&self, _app: &mut App) {}
}
