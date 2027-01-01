//! Game-time controls. Pause gates only simulation advancement; virtual time stays active.

use bevy::prelude::*;
use bevy::time::Virtual;

use crate::simulation::schedule::SimulationRunning;

#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GameSpeed {
    multiplier: u8,
}

impl Default for GameSpeed {
    fn default() -> Self {
        Self { multiplier: 1 }
    }
}

impl GameSpeed {
    pub(crate) const fn multiplier(self) -> u8 {
        self.multiplier
    }
}

pub(super) struct GameTimePlugin;

impl Plugin for GameTimePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<GameSpeed>()
            .add_systems(Update, handle_game_time_controls);
    }
}

fn handle_game_time_controls(
    keys: Res<ButtonInput<KeyCode>>,
    mut running: ResMut<SimulationRunning>,
    mut speed: ResMut<GameSpeed>,
    mut virtual_time: ResMut<Time<Virtual>>,
) {
    if keys.just_pressed(KeyCode::Space) {
        let should_run = !running.is_running();
        running.set_running(should_run);
    }
    if keys.just_pressed(KeyCode::BracketLeft) {
        speed.multiplier = speed.multiplier.saturating_sub(1).max(1);
        virtual_time.set_relative_speed(f32::from(speed.multiplier));
    }
    if keys.just_pressed(KeyCode::BracketRight) {
        speed.multiplier = speed.multiplier.saturating_add(1).min(3);
        virtual_time.set_relative_speed(f32::from(speed.multiplier));
    }
}
