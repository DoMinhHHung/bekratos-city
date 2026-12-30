//! Road Tool: converts focused-window input into correlated simulation commands.

use bevy::input::mouse::MouseButton;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::simulation::road::{
    RoadCommand, RoadCommandId, RoadCommandResult, RoadError, RoadNetwork, RoadTypeId, SegmentId,
    WorldPos,
};

const ROAD_TYPE_ID: u32 = 1;
const REMOVE_RADIUS_MM: i128 = 4_000;
const PREVIEW_HEIGHT_METRES: f32 = 0.08;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RoadToolMode {
    Build,
    Remove,
}

impl RoadToolMode {
    fn label(self) -> &'static str {
        match self {
            Self::Build => "Build (1)",
            Self::Remove => "Remove (2)",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PreviewCache {
    cursor: WorldPos,
    revision: u64,
    valid: bool,
}

#[derive(Resource, Debug)]
pub(super) struct RoadToolState {
    mode: RoadToolMode,
    next_command_id: u64,
    start: Option<WorldPos>,
    cursor: Option<WorldPos>,
    preview: Option<PreviewCache>,
    latest_command_id: Option<RoadCommandId>,
    latest_result: Option<Result<(), RoadError>>,
}

impl Default for RoadToolState {
    fn default() -> Self {
        Self {
            mode: RoadToolMode::Build,
            next_command_id: 1,
            start: None,
            cursor: None,
            preview: None,
            latest_command_id: None,
            latest_result: None,
        }
    }
}

impl RoadToolState {
    fn allocate_command_id(&mut self) -> Option<RoadCommandId> {
        let value = self.next_command_id;
        self.next_command_id = value.checked_add(1)?;
        Some(RoadCommandId::new(value))
    }

    pub(super) fn hud_text(&self) -> String {
        let cursor = self.cursor.map_or_else(
            || "Cursor: outside window / unavailable".to_owned(),
            |position| {
                format!(
                    "Cursor: x={} mm, y={} mm, z={} mm",
                    position.x, position.y, position.z
                )
            },
        );

        let command = match (self.latest_command_id, self.latest_result) {
            (None, _) => "Last command: none".to_owned(),
            (Some(id), None) => format!("Command #{}: pending", id.get()),
            (Some(id), Some(Ok(()))) => format!("Command #{}: accepted", id.get()),
            (Some(id), Some(Err(error))) => {
                format!("Command #{} rejected: {}", id.get(), road_error_name(error))
            }
        };

        format!("Road Tool: {}\n{}\n{}", self.mode.label(), cursor, command)
    }
}

pub(super) struct ToolsPlugin;

impl Plugin for ToolsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RoadToolState>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<ButtonInput<MouseButton>>()
            .add_systems(
                Update,
                (
                    update_cursor_from_camera,
                    handle_tool_shortcuts,
                    handle_mouse_actions,
                    update_build_preview,
                    read_road_command_results,
                )
                    .chain(),
            );
    }
}

fn update_cursor_from_camera(
    mut state: ResMut<RoadToolState>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &Transform), With<Camera3d>>,
    hovered_ui: Query<&Hovered, With<Node>>,
) {
    if is_pointer_over_ui(&hovered_ui) {
        state.cursor = None;
        state.preview = None;
        return;
    }
    let Ok(window) = windows.single() else {
        state.cursor = None;
        state.preview = None;
        return;
    };
    if !window.focused {
        state.cursor = None;
        state.preview = None;
        return;
    }
    let Some(cursor_position) = window.cursor_position() else {
        state.cursor = None;
        state.preview = None;
        return;
    };
    let Ok((camera, camera_transform)) = cameras.single() else {
        state.cursor = None;
        state.preview = None;
        return;
    };

    let camera_transform = GlobalTransform::from(*camera_transform);
    state.cursor = camera
        .viewport_to_world(&camera_transform, cursor_position)
        .ok()
        .and_then(|ray| ray_to_world_pos(ray.origin, ray.direction.as_vec3()));
}

fn handle_tool_shortcuts(keys: Res<ButtonInput<KeyCode>>, mut state: ResMut<RoadToolState>) {
    if keys.just_pressed(KeyCode::Digit1) {
        state.mode = RoadToolMode::Build;
        cancel_in_progress_action(&mut state);
    }
    if keys.just_pressed(KeyCode::Digit2) {
        state.mode = RoadToolMode::Remove;
        cancel_in_progress_action(&mut state);
    }
    if keys.just_pressed(KeyCode::Escape) {
        cancel_in_progress_action(&mut state);
    }
}

fn handle_mouse_actions(
    buttons: Res<ButtonInput<MouseButton>>,
    network: Res<RoadNetwork>,
    mut state: ResMut<RoadToolState>,
    mut commands: MessageWriter<RoadCommand>,
    hovered_ui: Query<&Hovered, With<Node>>,
) {
    if buttons.just_pressed(MouseButton::Right) {
        cancel_in_progress_action(&mut state);
        return;
    }

    if is_pointer_over_ui(&hovered_ui) || !buttons.just_pressed(MouseButton::Left) {
        return;
    }
    let Some(cursor) = state.cursor else {
        return;
    };

    match state.mode {
        RoadToolMode::Build => match state.start.take() {
            None => {
                state.start = Some(cursor);
                state.preview = None;
            }
            Some(start) => {
                if let Some(id) = state.allocate_command_id() {
                    commands.write(RoadCommand::BuildStraight {
                        id,
                        start,
                        end: cursor,
                        road_type: RoadTypeId::new(ROAD_TYPE_ID),
                    });
                    state.latest_command_id = Some(id);
                    state.latest_result = None;
                }
                state.preview = None;
            }
        },
        RoadToolMode::Remove => {
            if let Some(segment_id) = nearest_segment_within_remove_radius(&network, cursor)
                && let Some(id) = state.allocate_command_id()
            {
                commands.write(RoadCommand::RemoveSegment { id, segment_id });
                state.latest_command_id = Some(id);
                state.latest_result = None;
            }
        }
    }
}

fn is_pointer_over_ui(hovered_ui: &Query<&Hovered, With<Node>>) -> bool {
    hovered_ui.iter().any(|hovered| hovered.get())
}

fn cancel_in_progress_action(state: &mut RoadToolState) {
    state.start = None;
    state.preview = None;
}

fn update_build_preview(
    network: Res<RoadNetwork>,
    mut state: ResMut<RoadToolState>,
    mut gizmos: Gizmos,
) {
    let (Some(start), Some(cursor)) = (state.start, state.cursor) else {
        state.preview = None;
        return;
    };
    if state.mode != RoadToolMode::Build {
        state.preview = None;
        return;
    }

    let revision = network.revision();
    let cache_matches = state
        .preview
        .is_some_and(|preview| preview.cursor == cursor && preview.revision == revision);
    if !cache_matches {
        let command = RoadCommand::BuildStraight {
            id: RoadCommandId::new(0),
            start,
            end: cursor,
            road_type: RoadTypeId::new(ROAD_TYPE_ID),
        };
        state.preview = Some(PreviewCache {
            cursor,
            revision,
            valid: network.plan(command).is_ok(),
        });
    }

    let Some(preview) = state.preview else {
        return;
    };
    let color = if preview.valid {
        Color::srgb(0.15, 0.9, 0.3)
    } else {
        Color::srgb(0.95, 0.15, 0.1)
    };
    gizmos.line(
        world_position_to_bevy(start) + Vec3::Y * PREVIEW_HEIGHT_METRES,
        world_position_to_bevy(cursor) + Vec3::Y * PREVIEW_HEIGHT_METRES,
        color,
    );
}

fn read_road_command_results(
    mut results: MessageReader<RoadCommandResult>,
    mut state: ResMut<RoadToolState>,
) {
    for result in results.read() {
        if state.latest_command_id == Some(result.command_id) {
            state.latest_result = Some(result.result.as_ref().map(|_| ()).map_err(|error| *error));
        }
    }
}

/// Converts a finite downward world ray to a millimetre position on the y = 0 plane.
fn ray_to_world_pos(origin: Vec3, direction: Vec3) -> Option<WorldPos> {
    if !origin.is_finite() || !direction.is_finite() || direction.y >= 0.0 {
        return None;
    }

    let distance = -f64::from(origin.y) / f64::from(direction.y);
    if !distance.is_finite() || distance < 0.0 {
        return None;
    }

    let x = f64::from(origin.x) + f64::from(direction.x) * distance;
    let z = f64::from(origin.z) + f64::from(direction.z) * distance;
    let x_mm = (x * 1_000.0).round();
    let z_mm = (z * 1_000.0).round();
    if !x_mm.is_finite()
        || !z_mm.is_finite()
        || x_mm < i64::MIN as f64
        || x_mm >= i64::MAX as f64
        || z_mm < i64::MIN as f64
        || z_mm >= i64::MAX as f64
    {
        return None;
    }

    Some(WorldPos::new(x_mm as i64, 0, z_mm as i64))
}

fn world_position_to_bevy(position: WorldPos) -> Vec3 {
    Vec3::new(
        position.x as f32 / 1_000.0,
        position.y as f32 / 1_000.0,
        position.z as f32 / 1_000.0,
    )
}

/// Returns the closest segment no farther than 4 m from the cursor centreline point.
/// Equal distances are resolved deterministically by the smaller SegmentId.
fn nearest_segment_within_remove_radius(
    network: &RoadNetwork,
    cursor: WorldPos,
) -> Option<SegmentId> {
    network
        .segments()
        .filter_map(|segment| {
            let start = network.node(segment.start_node())?.position();
            let end = network.node(segment.end_node())?.position();
            Some((remove_distance(cursor, start, end)?, segment.id()))
        })
        .min_by(|(left, left_id), (right, right_id)| {
            // Cross-multiplication compares the two fractions exactly. Both are within the remove
            // radius, so the products stay well inside `i128` for in-bounds segments.
            (left.numerator * right.denominator)
                .cmp(&(right.numerator * left.denominator))
                .then_with(|| left_id.cmp(right_id))
        })
        .map(|(_, segment_id)| segment_id)
}

/// Exact squared distance in mm², as a fraction with a positive denominator.
struct SquaredDistance {
    numerator: i128,
    denominator: i128,
}

/// Distance from `point` to a finite segment, or `None` beyond the inclusive remove radius.
fn remove_distance(point: WorldPos, start: WorldPos, end: WorldPos) -> Option<SquaredDistance> {
    let delta = |a: WorldPos, b: WorldPos| {
        (
            i128::from(a.x) - i128::from(b.x),
            i128::from(a.z) - i128::from(b.z),
        )
    };
    let (dx, dz) = delta(end, start);
    let (px, pz) = delta(point, start);
    let length_squared = dx * dx + dz * dz;
    let projection = px.saturating_mul(dx).saturating_add(pz.saturating_mul(dz));
    let radius_squared = REMOVE_RADIUS_MM * REMOVE_RADIUS_MM;
    let to_endpoint = |(x, z): (i128, i128)| {
        let numerator = x.saturating_mul(x).saturating_add(z.saturating_mul(z));
        (numerator <= radius_squared).then_some(SquaredDistance {
            numerator,
            denominator: 1,
        })
    };

    if projection <= 0 {
        to_endpoint((px, pz))
    } else if projection >= length_squared {
        to_endpoint(delta(point, end))
    } else {
        let cross = dx.saturating_mul(pz).saturating_sub(dz.saturating_mul(px));
        let numerator = cross.saturating_mul(cross);
        (numerator <= radius_squared.saturating_mul(length_squared)).then_some(SquaredDistance {
            numerator,
            denominator: length_squared,
        })
    }
}

#[cfg(test)]
fn within_remove_radius(point: WorldPos, start: WorldPos, end: WorldPos) -> bool {
    remove_distance(point, start, end).is_some()
}

fn road_error_name(error: RoadError) -> &'static str {
    match error {
        RoadError::OutOfBounds => "OutOfBounds",
        RoadError::TooShort => "TooShort",
        RoadError::Overlapping => "Overlapping",
        RoadError::TooManySplits => "TooManySplits",
        RoadError::SegmentNotFound => "SegmentNotFound",
        RoadError::InvalidIntersection => "InvalidIntersection",
        RoadError::StalePlan => "StalePlan",
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bevy::app::FixedUpdate;
    use bevy::input::mouse::MouseButton;
    use bevy::picking::hover::Hovered;
    use bevy::prelude::*;
    use bevy::time::{TimePlugin, TimeUpdateStrategy};

    use crate::simulation::{
        SimulationPlugin,
        road::{
            RoadCommand, RoadCommandId, RoadCommandResult, RoadNetwork, RoadTypeId, SegmentId,
            WorldPos,
        },
    };

    use super::{
        RoadToolMode, RoadToolState, cancel_in_progress_action, handle_mouse_actions,
        handle_tool_shortcuts, nearest_segment_within_remove_radius, ray_to_world_pos,
        read_road_command_results, update_cursor_from_camera, within_remove_radius,
    };

    #[derive(Resource, Default)]
    struct SeenCommands(Vec<RoadCommand>);

    #[derive(Resource, Default)]
    struct SeenResults(Vec<RoadCommandResult>);

    fn capture_commands(mut reader: MessageReader<RoadCommand>, mut seen: ResMut<SeenCommands>) {
        seen.0.extend(reader.read().copied());
    }

    fn capture_results(
        mut reader: MessageReader<RoadCommandResult>,
        mut seen: ResMut<SeenResults>,
    ) {
        seen.0.extend(reader.read().cloned());
    }

    #[test]
    fn ray_conversion_rounds_positive_and_negative_mm_coordinates() {
        let positive = ray_to_world_pos(Vec3::new(1.2344, 10.0, -2.3454), Vec3::NEG_Y).unwrap();
        assert_eq!(positive, WorldPos::new(1_234, 0, -2_345));

        let positive_half_mm = ray_to_world_pos(Vec3::new(0.0005, 1.0, 0.0), Vec3::NEG_Y).unwrap();
        let negative_half_mm = ray_to_world_pos(Vec3::new(-0.0005, 1.0, 0.0), Vec3::NEG_Y).unwrap();
        assert_eq!(positive_half_mm.x, 1);
        assert_eq!(negative_half_mm.x, -1);
        assert_eq!(positive_half_mm.y, 0);
        assert_eq!(positive_half_mm.z, 0);
    }

    #[test]
    fn ray_conversion_rejects_parallel_upward_non_finite_and_behind_plane_rays() {
        assert!(ray_to_world_pos(Vec3::new(0.0, 1.0, 0.0), Vec3::X).is_none());
        assert!(ray_to_world_pos(Vec3::new(0.0, 1.0, 0.0), Vec3::Y).is_none());
        assert!(ray_to_world_pos(Vec3::new(f32::NAN, 1.0, 0.0), Vec3::NEG_Y).is_none());
        assert!(
            ray_to_world_pos(Vec3::new(0.0, 1.0, 0.0), Vec3::new(0.0, f32::INFINITY, 0.0))
                .is_none()
        );
        assert!(ray_to_world_pos(Vec3::new(0.0, -1.0, 0.0), Vec3::NEG_Y).is_none());
    }

    fn build_parallel_network() -> (RoadNetwork, SegmentId) {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        for (id, z) in [(1, -4_000), (2, 4_000)] {
            app.world_mut()
                .write_message(RoadCommand::BuildStraight {
                    id: RoadCommandId::new(id),
                    start: WorldPos::new(-8_000, 0, z),
                    end: WorldPos::new(8_000, 0, z),
                    road_type: RoadTypeId::new(1),
                })
                .expect("road command messages are initialized");
            app.world_mut().run_schedule(FixedUpdate);
        }
        let network = app.world().resource::<RoadNetwork>().clone();
        let first_id = network.segments().next().unwrap().id();
        (network, first_id)
    }

    #[test]
    fn remove_selection_uses_nearest_segment_with_smaller_id_on_tie() {
        let (network, first_id) = build_parallel_network();
        assert_eq!(
            nearest_segment_within_remove_radius(&network, WorldPos::new(0, 0, 0)),
            Some(first_id)
        );
        assert_eq!(
            nearest_segment_within_remove_radius(&network, WorldPos::new(0, 0, 8_001)),
            None
        );
    }

    #[test]
    fn equal_sloped_distances_are_resolved_by_segment_id() {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        // Both roads are exactly sqrt(12_235_600) mm from the origin; `f64` ranked the second first.
        for (id, start, end) in [
            (1, (-15_470, -9_217), (24_570, 26_819)),
            (2, (-23_660, -26_000), (15_990, 9_685)),
        ] {
            app.world_mut().write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(id),
                start: WorldPos::new(start.0, 0, start.1),
                end: WorldPos::new(end.0, 0, end.1),
                road_type: RoadTypeId::new(1),
            });
            app.world_mut().run_schedule(FixedUpdate);
        }

        let network = app.world().resource::<RoadNetwork>();
        assert_eq!(network.segments().count(), 2);
        let first = network.segments().map(|segment| segment.id()).min();
        assert_eq!(
            nearest_segment_within_remove_radius(network, WorldPos::new(0, 0, 0)),
            first
        );
    }

    #[test]
    fn cancelling_an_incomplete_build_sends_no_command() {
        let mut app = App::new();
        app.insert_resource(RoadNetwork::default());
        app.init_resource::<RoadToolState>();
        app.init_resource::<ButtonInput<KeyCode>>();
        app.init_resource::<ButtonInput<MouseButton>>();
        app.add_message::<RoadCommand>();
        app.init_resource::<SeenCommands>();
        app.add_systems(
            Update,
            (
                handle_tool_shortcuts,
                handle_mouse_actions,
                capture_commands,
            )
                .chain(),
        );

        {
            let mut state = app.world_mut().resource_mut::<RoadToolState>();
            state.mode = RoadToolMode::Build;
            state.start = Some(WorldPos::new(0, 0, 0));
            state.cursor = Some(WorldPos::new(8_000, 0, 0));
        }
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();

        assert!(app.world().resource::<RoadToolState>().start.is_none());
        assert!(app.world().resource::<SeenCommands>().0.is_empty());
    }

    #[test]
    fn clicking_over_hud_does_not_start_or_submit_a_road_command() {
        let mut app = App::new();
        app.insert_resource(RoadNetwork::default());
        app.init_resource::<RoadToolState>();
        app.init_resource::<ButtonInput<MouseButton>>();
        app.add_message::<RoadCommand>();
        app.init_resource::<SeenCommands>();
        app.world_mut().spawn((Node::default(), Hovered(true)));
        app.world_mut().resource_mut::<RoadToolState>().cursor = Some(WorldPos::new(0, 0, 0));
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.add_systems(Update, (handle_mouse_actions, capture_commands).chain());
        app.update();
        assert!(app.world().resource::<RoadToolState>().start.is_none());
        assert!(app.world().resource::<SeenCommands>().0.is_empty());
    }

    #[test]
    fn hovering_hud_clears_cursor_and_preview() {
        let mut app = App::new();
        app.init_resource::<RoadToolState>();
        app.world_mut().spawn((Node::default(), Hovered(true)));
        {
            let mut state = app.world_mut().resource_mut::<RoadToolState>();
            state.cursor = Some(WorldPos::new(1_000, 0, 2_000));
            state.start = Some(WorldPos::new(0, 0, 0));
            state.preview = Some(super::PreviewCache {
                cursor: WorldPos::new(1_000, 0, 2_000),
                revision: 0,
                valid: true,
            });
        }
        app.add_systems(Update, update_cursor_from_camera);
        app.update();
        let state = app.world().resource::<RoadToolState>();
        assert!(state.cursor.is_none());
        assert!(state.preview.is_none());
    }

    #[test]
    fn remove_radius_is_inclusive_on_a_sloped_segment() {
        let start = WorldPos::new(-6_400, 0, -200);
        let end = WorldPos::new(357_600, 0, -273_200);
        assert!(within_remove_radius(WorldPos::new(0, 0, 0), start, end));
        assert!(!within_remove_radius(WorldPos::new(0, 0, 1), start, end));
    }

    #[test]
    fn two_click_build_emits_one_command_and_receives_its_result_via_app_update() {
        let mut app = App::new();
        app.add_plugins((TimePlugin, SimulationPlugin));
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            100,
        )));
        app.init_resource::<RoadToolState>();
        app.init_resource::<ButtonInput<KeyCode>>();
        app.init_resource::<ButtonInput<MouseButton>>();
        app.init_resource::<SeenCommands>();
        app.init_resource::<SeenResults>();
        app.add_systems(
            Update,
            (
                handle_tool_shortcuts,
                handle_mouse_actions,
                capture_commands,
                read_road_command_results,
                capture_results,
            )
                .chain(),
        );

        app.world_mut().resource_mut::<RoadToolState>().cursor = Some(WorldPos::new(0, 0, 0));
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        assert!(app.world().resource::<SeenCommands>().0.is_empty());
        assert!(app.world().resource::<RoadToolState>().start.is_some());

        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut().resource_mut::<RoadToolState>().cursor = Some(WorldPos::new(8_000, 0, 0));
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();

        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.update();

        let commands = &app.world().resource::<SeenCommands>().0;
        assert_eq!(commands.len(), 1);
        let command_id = commands[0].id();
        assert_eq!(command_id.get(), 1);
        assert!(matches!(
            commands[0],
            RoadCommand::BuildStraight {
                start,
                end,
                road_type,
                ..
            } if start == WorldPos::new(0, 0, 0)
                && end == WorldPos::new(8_000, 0, 0)
                && road_type == RoadTypeId::new(1)
        ));

        let results = &app.world().resource::<SeenResults>().0;
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].command_id, command_id);
        assert!(results[0].result.is_ok());
        assert_eq!(
            app.world().resource::<RoadToolState>().latest_result,
            Some(Ok(()))
        );
        assert_eq!(app.world().resource::<RoadNetwork>().segments().count(), 1);
    }

    #[test]
    fn command_ids_increase_monotonically() {
        let mut state = RoadToolState::default();
        assert_eq!(state.allocate_command_id().unwrap().get(), 1);
        assert_eq!(state.allocate_command_id().unwrap().get(), 2);
        assert_eq!(state.allocate_command_id().unwrap().get(), 3);
    }

    #[test]
    fn cancel_helper_clears_preview_and_start_without_switching_mode() {
        let mut state = RoadToolState {
            mode: RoadToolMode::Remove,
            start: Some(WorldPos::new(1, 0, 2)),
            preview: Some(super::PreviewCache {
                cursor: WorldPos::new(3, 0, 4),
                revision: 1,
                valid: true,
            }),
            ..default()
        };
        cancel_in_progress_action(&mut state);
        assert_eq!(state.mode, RoadToolMode::Remove);
        assert!(state.start.is_none());
        assert!(state.preview.is_none());
    }
}
