//! Shared runtime foundations used by the other layers.
//! Owns common time, map primitives, persistence boundaries, and cross-system contracts.

use bevy::prelude::{App, Plugin};

pub(crate) mod events;
pub(crate) mod map;
pub(crate) mod save;
pub mod schedule;
pub(crate) mod time;

/// Composes shared foundation plugins; runtime system order is configured with schedules and SystemSet.
pub struct CorePlugin;

impl Plugin for CorePlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            schedule::SchedulePlugin,
            events::CoreEventsPlugin,
            map::MapPlugin,
            save::SavePlugin,
            time::GameTimePlugin,
        ));
    }
}
