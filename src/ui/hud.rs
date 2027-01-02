//! Minimal road-tool HUD for current mode, cursor position, and correlated command feedback.

use bevy::picking::hover::Hovered;
use bevy::prelude::*;

use crate::{
    core::{save::SaveStatus, time::GameSpeed},
    presentation::service_overlay::ServiceOverlayMode,
    simulation::schedule::SimulationRunning,
};

use super::tools::RoadToolState;

#[derive(Component)]
pub(super) struct RoadHud;

pub(super) struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn_road_hud)
            .add_systems(Update, update_road_hud);
    }
}

fn spawn_road_hud(
    mut commands: Commands,
    state: Res<RoadToolState>,
    running: Res<SimulationRunning>,
    speed: Res<GameSpeed>,
    overlay: Res<ServiceOverlayMode>,
    save_status: Res<SaveStatus>,
) {
    commands.spawn((
        Text::new(hud_text(
            &state,
            &running,
            *speed,
            *overlay,
            save_status.message(),
        )),
        TextFont {
            font_size: FontSize::Px(14.0),
            ..default()
        },
        TextColor(Color::srgb(0.92, 0.94, 0.96)),
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(12.0),
            top: Val::Px(12.0),
            padding: UiRect::all(Val::Px(10.0)),
            ..default()
        },
        BackgroundColor(Color::srgba(0.035, 0.045, 0.055, 0.88)),
        RoadHud,
        Hovered::default(),
    ));
}

fn update_road_hud(
    state: Res<RoadToolState>,
    running: Res<SimulationRunning>,
    speed: Res<GameSpeed>,
    overlay: Res<ServiceOverlayMode>,
    save_status: Res<SaveStatus>,
    mut labels: Query<&mut Text, With<RoadHud>>,
) {
    let content = hud_text(&state, &running, *speed, *overlay, save_status.message());
    for mut label in &mut labels {
        if label.0 != content {
            label.0.clone_from(&content);
        }
    }
}

fn hud_text(
    state: &RoadToolState,
    running: &SimulationRunning,
    speed: GameSpeed,
    overlay: ServiceOverlayMode,
    save_status: &str,
) -> String {
    let status = if save_status.is_empty() {
        String::new()
    } else {
        format!("\n{save_status}")
    };
    format!(
        "{}\nSimulation: {} | speed: {}x | overlay: {}\nSpace pause/resume | [ ] speed | 3/4/5 zone | 6 clear | 7 facility | Tab type | 8 remove | O overlay | V density{}",
        state.hud_text(),
        if running.is_running() {
            "Running"
        } else {
            "Paused"
        },
        speed.multiplier(),
        overlay.label(),
        status,
    )
}
