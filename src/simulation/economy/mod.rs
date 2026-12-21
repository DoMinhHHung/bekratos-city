//! City economy: budgets, taxes, operating costs, revenue, and financial policy.
//! Economic state changes only through validated simulation commands and systems.

use bevy::prelude::{App, Plugin};

pub(super) struct EconomyPlugin;

impl Plugin for EconomyPlugin {
    fn build(&self, _app: &mut App) {}
}
