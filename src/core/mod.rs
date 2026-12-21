//! Shared runtime foundations used by the other layers.
//! Owns common time, map primitives, persistence boundaries, and cross-system contracts.

use bevy::prelude::{App, Plugin};

pub(crate) mod events;
pub(crate) mod map;
pub(crate) mod save;
pub(crate) mod time;

/// Registers shared foundations before simulation, presentation, and UI plugins.
pub(crate) struct CorePlugin;

impl Plugin for CorePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            events::CoreEventsPlugin,
            map::MapPlugin,
            save::SavePlugin,
            time::GameTimePlugin,
        ));
    }
}
