//! Visual-only effects such as particles, weather presentation, and transient feedback.
//! Effects observe simulation outcomes but must not mutate authoritative domain state.

use bevy::prelude::{App, Plugin};

pub(super) struct EffectsPlugin;

impl Plugin for EffectsPlugin {
    fn build(&self, _app: &mut App) {}
}
