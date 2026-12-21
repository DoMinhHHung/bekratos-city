//! Utility networks: electricity, water, sewage, waste, and other city infrastructure.
//! Utility coverage and capacity are simulation facts, not visual effects.

use bevy::prelude::{App, Plugin};

pub(super) struct UtilityPlugin;

impl Plugin for UtilityPlugin {
    fn build(&self, _app: &mut App) {}
}
