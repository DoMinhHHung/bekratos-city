//! Shared communication contracts between independent systems.
//! Message/event types and registration will be added with the first owning feature.

use bevy::prelude::{App, Plugin};

pub(super) struct CoreEventsPlugin;

impl Plugin for CoreEventsPlugin {
    fn build(&self, _app: &mut App) {}
}
