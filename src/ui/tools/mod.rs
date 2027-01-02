//! Road Tool: converts focused-window input into correlated simulation commands.

use bevy::input::mouse::MouseButton;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;

use crate::simulation::{
    building::BuildingState,
    facility::{
        FacilityCatalog, FacilityCommand, FacilityCommandError, FacilityCommandId,
        FacilityCommandResult, FacilityState,
    },
    road::{
        RoadCommand, RoadCommandId, RoadCommandResult, RoadError, RoadNetwork, RoadTypeId,
        SegmentId, WorldPos,
    },
    zoning::{
        CELL_SIZE_MM, CellId, MAX_ZONE_COMMAND_CELLS, ZoneCategory, ZoneCommand, ZoneCommandError,
        ZoneCommandId, ZoneCommandResult, ZoneDensity, ZoningState, can_zone, zoneable_cells,
    },
};

const ROAD_TYPE_ID: u32 = 1;
const REMOVE_RADIUS_MM: i128 = 4_000;
const PREVIEW_HEIGHT_METRES: f32 = 0.08;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RoadToolMode {
    Build,
    Remove,
    ZoneResidential,
    ZoneCommercial,
    ZoneIndustrial,
    ZoneClear,
    FacilityPlace,
    FacilityRemove,
}

impl RoadToolMode {
    fn label(self) -> &'static str {
        match self {
            Self::Build => "Build road (1)",
            Self::Remove => "Remove road (2)",
            Self::ZoneResidential => "Zone Residential (3)",
            Self::ZoneCommercial => "Zone Commercial (4)",
            Self::ZoneIndustrial => "Zone Industrial (5)",
            Self::ZoneClear => "Clear zones (6)",
            Self::FacilityPlace => "Place facility (7)",
            Self::FacilityRemove => "Remove facility (8)",
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PreviewCache {
    cursor: WorldPos,
    revision: u64,
    valid: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FacilityPreviewCache {
    mode: RoadToolMode,
    cell: CellId,
    revision: u64,
    definition_id: Option<String>,
    valid: bool,
}

#[derive(Clone, Copy)]
struct FacilityPreviewResources<'a> {
    catalog: Option<&'a FacilityCatalog>,
    roads: &'a RoadNetwork,
    zones: &'a ZoningState,
    buildings: &'a BuildingState,
    facilities: &'a FacilityState,
}

#[derive(Debug, Clone)]
struct ZonePreviewCache {
    from: CellId,
    to: CellId,
    revision: u64,
    eligible: Option<Vec<CellId>>,
}

#[derive(Resource, Debug)]
pub(super) struct RoadToolState {
    mode: RoadToolMode,
    next_command_id: u64,
    start: Option<WorldPos>,
    cursor: Option<WorldPos>,
    preview: Option<PreviewCache>,
    zone_drag_start: Option<CellId>,
    zone_preview: Option<ZonePreviewCache>,
    facility_preview: Option<FacilityPreviewCache>,
    selected_facility_id: Option<String>,
    zone_density: ZoneDensity,
    latest_zone_command_id: Option<ZoneCommandId>,
    latest_zone_result: Option<Result<(), ZoneCommandError>>,
    latest_facility_command_id: Option<FacilityCommandId>,
    latest_facility_result: Option<Result<(), FacilityCommandError>>,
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
            zone_drag_start: None,
            zone_preview: None,
            facility_preview: None,
            selected_facility_id: None,
            zone_density: ZoneDensity::Low,
            latest_zone_command_id: None,
            latest_zone_result: None,
            latest_facility_command_id: None,
            latest_facility_result: None,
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

    fn allocate_zone_command_id(&mut self) -> Option<ZoneCommandId> {
        let value = self.next_command_id;
        self.next_command_id = value.checked_add(1)?;
        Some(ZoneCommandId::new(value))
    }

    fn allocate_facility_command_id(&mut self) -> Option<FacilityCommandId> {
        let value = self.next_command_id;
        self.next_command_id = value.checked_add(1)?;
        Some(FacilityCommandId::new(value))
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

        let zone_command = match (self.latest_zone_command_id, self.latest_zone_result) {
            (None, _) => "Last zone command: none".to_owned(),
            (Some(id), None) => format!("Zone command #{}: pending", id.get()),
            (Some(id), Some(Ok(()))) => format!("Zone command #{}: accepted", id.get()),
            (Some(id), Some(Err(error))) => {
                format!("Zone command #{} rejected: {error:?}", id.get())
            }
        };
        let facility_command = match (self.latest_facility_command_id, self.latest_facility_result)
        {
            (None, _) => "Last facility command: none".to_owned(),
            (Some(id), None) => format!("Facility command #{}: pending", id.get()),
            (Some(id), Some(Ok(()))) => format!("Facility command #{}: accepted", id.get()),
            (Some(id), Some(Err(error))) => {
                format!(
                    "Facility command #{} rejected: {}",
                    id.get(),
                    facility_error_name(error)
                )
            }
        };
        format!(
            "Tool: {} | Density: {:?} | Facility: {}\n{}\n{}\n{}\n{}",
            self.mode.label(),
            self.zone_density,
            self.selected_facility_id.as_deref().unwrap_or("none"),
            cursor,
            command,
            zone_command,
            facility_command
        )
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
                    handle_zone_mouse_actions,
                    handle_facility_mouse_actions,
                    update_build_preview,
                    read_road_command_results,
                    read_zone_command_results,
                    read_facility_command_results,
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

fn handle_tool_shortcuts(
    keys: Res<ButtonInput<KeyCode>>,
    catalog: Option<Res<FacilityCatalog>>,
    mut state: ResMut<RoadToolState>,
) {
    if keys.just_pressed(KeyCode::Digit1) {
        state.mode = RoadToolMode::Build;
        cancel_in_progress_action(&mut state);
    }
    if keys.just_pressed(KeyCode::Digit2) {
        state.mode = RoadToolMode::Remove;
        cancel_in_progress_action(&mut state);
    }
    if keys.just_pressed(KeyCode::Digit3) {
        state.mode = RoadToolMode::ZoneResidential;
        cancel_in_progress_action(&mut state);
    }
    if keys.just_pressed(KeyCode::Digit4) {
        state.mode = RoadToolMode::ZoneCommercial;
        cancel_in_progress_action(&mut state);
    }
    if keys.just_pressed(KeyCode::Digit5) {
        state.mode = RoadToolMode::ZoneIndustrial;
        cancel_in_progress_action(&mut state);
    }
    if keys.just_pressed(KeyCode::Digit6) {
        state.mode = RoadToolMode::ZoneClear;
        cancel_in_progress_action(&mut state);
    }
    if keys.just_pressed(KeyCode::Digit7) {
        state.mode = RoadToolMode::FacilityPlace;
        if state.selected_facility_id.is_none() {
            state.selected_facility_id = catalog
                .as_ref()
                .and_then(|catalog| catalog.facilities().keys().next().cloned());
        }
        cancel_in_progress_action(&mut state);
    }
    if keys.just_pressed(KeyCode::Digit8) {
        state.mode = RoadToolMode::FacilityRemove;
        cancel_in_progress_action(&mut state);
    }
    if keys.just_pressed(KeyCode::Tab)
        && state.mode == RoadToolMode::FacilityPlace
        && let Some(catalog) = catalog.as_deref()
    {
        state.selected_facility_id =
            next_facility_definition_id(catalog, state.selected_facility_id.as_deref());
        state.facility_preview = None;
    }
    if keys.just_pressed(KeyCode::KeyV) {
        state.zone_density = match state.zone_density {
            ZoneDensity::Low => ZoneDensity::High,
            ZoneDensity::High => ZoneDensity::Low,
        };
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
        RoadToolMode::ZoneResidential
        | RoadToolMode::ZoneCommercial
        | RoadToolMode::ZoneIndustrial
        | RoadToolMode::ZoneClear
        | RoadToolMode::FacilityPlace
        | RoadToolMode::FacilityRemove => {}
    }
}

fn handle_zone_mouse_actions(
    buttons: Res<ButtonInput<MouseButton>>,
    mut state: ResMut<RoadToolState>,
    mut commands: MessageWriter<ZoneCommand>,
    hovered_ui: Query<&Hovered, With<Node>>,
) {
    if buttons.just_pressed(MouseButton::Right) {
        cancel_in_progress_action(&mut state);
        return;
    }
    let is_zone_mode = matches!(
        state.mode,
        RoadToolMode::ZoneResidential
            | RoadToolMode::ZoneCommercial
            | RoadToolMode::ZoneIndustrial
            | RoadToolMode::ZoneClear
    );
    if !is_zone_mode {
        return;
    }

    // Losing the pointer (outside the window, unfocused or over the HUD) cancels the drag at once,
    // even while the button is still held. A road's first point is left alone.
    let cursor = state.cursor.map(CellId::from_world_position);
    let Some(cursor) = cursor.filter(|_| !is_pointer_over_ui(&hovered_ui)) else {
        state.zone_drag_start = None;
        state.zone_preview = None;
        return;
    };

    if buttons.just_pressed(MouseButton::Left) {
        state.zone_drag_start = Some(cursor);
        state.zone_preview = None;
    }
    if buttons.just_released(MouseButton::Left) {
        if let Some(from) = state.zone_drag_start.take()
            && let Some(id) = state.allocate_zone_command_id()
        {
            let command = match state.mode {
                RoadToolMode::ZoneResidential => Some(ZoneCommand::SetZone {
                    id,
                    from,
                    to: cursor,
                    category: ZoneCategory::Residential,
                    density: state.zone_density,
                }),
                RoadToolMode::ZoneCommercial => Some(ZoneCommand::SetZone {
                    id,
                    from,
                    to: cursor,
                    category: ZoneCategory::Commercial,
                    density: state.zone_density,
                }),
                RoadToolMode::ZoneIndustrial => Some(ZoneCommand::SetZone {
                    id,
                    from,
                    to: cursor,
                    category: ZoneCategory::Industrial,
                    density: state.zone_density,
                }),
                RoadToolMode::ZoneClear => Some(ZoneCommand::ClearZone {
                    id,
                    from,
                    to: cursor,
                }),
                RoadToolMode::Build
                | RoadToolMode::Remove
                | RoadToolMode::FacilityPlace
                | RoadToolMode::FacilityRemove => None,
            };
            if let Some(command) = command {
                commands.write(command);
                state.latest_zone_command_id = Some(id);
                state.latest_zone_result = None;
            }
        }
        state.zone_preview = None;
    }
}

fn next_facility_definition_id(catalog: &FacilityCatalog, current: Option<&str>) -> Option<String> {
    let ids = catalog.facilities().keys().collect::<Vec<_>>();
    if ids.is_empty() {
        return None;
    }
    let next = current
        .and_then(|current| ids.iter().position(|id| id.as_str() == current))
        .map_or(0, |index| (index + 1) % ids.len());
    Some(ids[next].clone())
}

fn facility_cell_is_valid(
    mode: RoadToolMode,
    cell: CellId,
    definition_id: Option<&str>,
    resources: FacilityPreviewResources<'_>,
) -> bool {
    match mode {
        RoadToolMode::FacilityPlace => {
            cell.is_within_world_bounds()
                && definition_id.is_some_and(|id| {
                    resources
                        .catalog
                        .is_some_and(|catalog| catalog.definition(id).is_some())
                })
                && can_zone(cell, resources.roads)
                && resources.zones.zone(cell).is_none()
                && resources.buildings.building(cell).is_none()
                && !resources.facilities.contains(cell)
        }
        RoadToolMode::FacilityRemove => resources.facilities.contains(cell),
        RoadToolMode::Build
        | RoadToolMode::Remove
        | RoadToolMode::ZoneResidential
        | RoadToolMode::ZoneCommercial
        | RoadToolMode::ZoneIndustrial
        | RoadToolMode::ZoneClear => false,
    }
}

fn handle_facility_mouse_actions(
    buttons: Res<ButtonInput<MouseButton>>,
    mut state: ResMut<RoadToolState>,
    mut commands: MessageWriter<FacilityCommand>,
    hovered_ui: Query<&Hovered, With<Node>>,
) {
    if !matches!(
        state.mode,
        RoadToolMode::FacilityPlace | RoadToolMode::FacilityRemove
    ) {
        return;
    }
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
    let cell = CellId::from_world_position(cursor);
    let Some(id) = state.allocate_facility_command_id() else {
        return;
    };
    let command = match state.mode {
        RoadToolMode::FacilityPlace => {
            let Some(definition_id) = state.selected_facility_id.clone() else {
                return;
            };
            FacilityCommand::Place {
                id,
                cell,
                definition_id,
            }
        }
        RoadToolMode::FacilityRemove => FacilityCommand::Remove { id, cell },
        RoadToolMode::Build
        | RoadToolMode::Remove
        | RoadToolMode::ZoneResidential
        | RoadToolMode::ZoneCommercial
        | RoadToolMode::ZoneIndustrial
        | RoadToolMode::ZoneClear => return,
    };
    commands.write(command);
    state.latest_facility_command_id = Some(id);
    state.latest_facility_result = None;
    state.facility_preview = None;
}

fn facility_error_name(error: FacilityCommandError) -> &'static str {
    match error {
        FacilityCommandError::UnknownDefinition => "UnknownDefinition",
        FacilityCommandError::OutsideWorld => "OutsideWorld",
        FacilityCommandError::NotZoneable => "NotZoneable",
        FacilityCommandError::CellIsZoned => "CellIsZoned",
        FacilityCommandError::Occupied => "Occupied",
        FacilityCommandError::MissingFacility => "MissingFacility",
    }
}

fn read_facility_command_results(
    mut results: MessageReader<FacilityCommandResult>,
    mut state: ResMut<RoadToolState>,
) {
    for result in results.read() {
        if state.latest_facility_command_id == Some(result.command_id) {
            state.latest_facility_result =
                Some(result.result.as_ref().map(|_| ()).map_err(|error| *error));
        }
    }
}

fn is_pointer_over_ui(hovered_ui: &Query<&Hovered, With<Node>>) -> bool {
    hovered_ui.iter().any(|hovered| hovered.get())
}

fn cancel_in_progress_action(state: &mut RoadToolState) {
    state.start = None;
    state.cursor = None;
    state.preview = None;
    state.zone_drag_start = None;
    state.zone_preview = None;
    state.facility_preview = None;
    state.latest_zone_command_id = None;
    state.latest_zone_result = None;
    state.latest_facility_command_id = None;
    state.latest_facility_result = None;
    state.latest_command_id = None;
    state.latest_result = None;
}

pub(crate) fn cancel_interaction_after_load(world: &mut World) {
    if let Some(mut state) = world.get_resource_mut::<RoadToolState>() {
        cancel_in_progress_action(&mut state);
    }
}

fn update_build_preview(
    network: Res<RoadNetwork>,
    catalog: Option<Res<FacilityCatalog>>,
    zones: Res<ZoningState>,
    buildings: Res<BuildingState>,
    facilities: Res<FacilityState>,
    mut state: ResMut<RoadToolState>,
    mut gizmos: Gizmos,
) {
    if matches!(
        state.mode,
        RoadToolMode::FacilityPlace | RoadToolMode::FacilityRemove
    ) {
        state.preview = None;
        state.zone_preview = None;
        let Some(cursor) = state.cursor else {
            state.facility_preview = None;
            return;
        };
        let cell = CellId::from_world_position(cursor);
        let definition_id = state.selected_facility_id.clone();
        let cache_matches = state.facility_preview.as_ref().is_some_and(|preview| {
            preview.mode == state.mode
                && preview.cell == cell
                && preview.revision == network.revision()
                && preview.definition_id == definition_id
                && !zones.is_changed()
                && !buildings.is_changed()
                && !facilities.is_changed()
                && catalog.as_ref().is_none_or(|value| !value.is_changed())
        });
        if !cache_matches {
            let valid = facility_cell_is_valid(
                state.mode,
                cell,
                definition_id.as_deref(),
                FacilityPreviewResources {
                    catalog: catalog.as_deref(),
                    roads: &network,
                    zones: &zones,
                    buildings: &buildings,
                    facilities: &facilities,
                },
            );
            state.facility_preview = Some(FacilityPreviewCache {
                mode: state.mode,
                cell,
                revision: network.revision(),
                definition_id,
                valid,
            });
        }
        if let Some(preview) = state.facility_preview.as_ref() {
            let min_x = preview.cell.x as f32 * CELL_SIZE_MM as f32 / 1_000.0;
            let min_z = preview.cell.z as f32 * CELL_SIZE_MM as f32 / 1_000.0;
            let max_x = min_x + CELL_SIZE_MM as f32 / 1_000.0;
            let max_z = min_z + CELL_SIZE_MM as f32 / 1_000.0;
            let color = if preview.valid {
                Color::srgb(0.15, 0.9, 0.3)
            } else {
                Color::srgb(0.95, 0.15, 0.1)
            };
            draw_rectangle_outline(&mut gizmos, min_x, min_z, max_x, max_z, color);
        }
        return;
    }
    state.facility_preview = None;

    if let Some(from) = state.zone_drag_start
        && let Some(cursor) = state.cursor
        && matches!(
            state.mode,
            RoadToolMode::ZoneResidential
                | RoadToolMode::ZoneCommercial
                | RoadToolMode::ZoneIndustrial
                | RoadToolMode::ZoneClear
        )
    {
        let to = CellId::from_world_position(cursor);
        let min = CellId::new(from.x.min(to.x), from.z.min(to.z));
        let max = CellId::new(from.x.max(to.x), from.z.max(to.z));
        let revision = network.revision();
        let cache_matches = state.zone_preview.as_ref().is_some_and(|preview| {
            preview.from == min && preview.to == max && preview.revision == revision
        });
        if !cache_matches {
            state.zone_preview = Some(ZonePreviewCache {
                from: min,
                to: max,
                revision,
                eligible: if state.mode == RoadToolMode::ZoneClear {
                    let side =
                        |low: i64, high: i64| (i128::from(high) - i128::from(low) + 1) as u128;
                    let area = side(min.x, max.x).saturating_mul(side(min.z, max.z));
                    (area <= u128::from(MAX_ZONE_COMMAND_CELLS)).then(|| {
                        (min.x..=max.x)
                            .flat_map(|x| (min.z..=max.z).map(move |z| CellId::new(x, z)))
                            .collect()
                    })
                } else {
                    zoneable_cells(min, max, &network)
                },
            });
        }
        if let Some(preview) = state.zone_preview.as_ref() {
            draw_zone_preview(&mut gizmos, preview);
        }
        state.preview = None;
        return;
    }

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

fn draw_zone_preview(gizmos: &mut Gizmos, preview: &ZonePreviewCache) {
    let eligible = preview.eligible.as_deref();
    let Some(eligible) = eligible else {
        let min_x = preview.from.x as f32 * CELL_SIZE_MM as f32 / 1_000.0;
        let min_z = preview.from.z as f32 * CELL_SIZE_MM as f32 / 1_000.0;
        let max_x = (preview.to.x + 1) as f32 * CELL_SIZE_MM as f32 / 1_000.0;
        let max_z = (preview.to.z + 1) as f32 * CELL_SIZE_MM as f32 / 1_000.0;
        draw_rectangle_outline(
            gizmos,
            min_x,
            min_z,
            max_x,
            max_z,
            Color::srgb(0.95, 0.12, 0.1),
        );
        return;
    };

    for x in preview.from.x..=preview.to.x {
        for z in preview.from.z..=preview.to.z {
            let cell = CellId::new(x, z);
            let min_x = x as f32 * CELL_SIZE_MM as f32 / 1_000.0;
            let min_z = z as f32 * CELL_SIZE_MM as f32 / 1_000.0;
            let max_x = min_x + CELL_SIZE_MM as f32 / 1_000.0;
            let max_z = min_z + CELL_SIZE_MM as f32 / 1_000.0;
            let color = // Sorted by `x`, then `z`, which is the `CellId` order.
            if eligible.binary_search(&cell).is_ok() {
                Color::srgb(0.15, 0.9, 0.3)
            } else {
                Color::srgb(0.95, 0.15, 0.1)
            };
            draw_rectangle_outline(gizmos, min_x, min_z, max_x, max_z, color);
        }
    }
}

fn draw_rectangle_outline(
    gizmos: &mut Gizmos,
    min_x: f32,
    min_z: f32,
    max_x: f32,
    max_z: f32,
    color: Color,
) {
    let y = 0.085;
    let a = Vec3::new(min_x, y, min_z);
    let b = Vec3::new(max_x, y, min_z);
    let c = Vec3::new(max_x, y, max_z);
    let d = Vec3::new(min_x, y, max_z);
    gizmos.line(a, b, color);
    gizmos.line(b, c, color);
    gizmos.line(c, d, color);
    gizmos.line(d, a, color);
}

fn read_zone_command_results(
    mut results: MessageReader<ZoneCommandResult>,
    mut state: ResMut<RoadToolState>,
) {
    for result in results.read() {
        if state.latest_zone_command_id == Some(result.command_id) {
            state.latest_zone_result =
                Some(result.result.as_ref().map(|_| ()).map_err(|error| *error));
        }
    }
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
        facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog},
        road::{
            RoadCommand, RoadCommandId, RoadCommandResult, RoadNetwork, RoadTypeId, SegmentId,
            WorldPos,
        },
        zoning::{CellId, ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity},
    };

    use super::{
        FacilityPreviewResources, RoadToolMode, RoadToolState, cancel_in_progress_action,
        facility_cell_is_valid, handle_facility_mouse_actions, handle_mouse_actions,
        handle_tool_shortcuts, handle_zone_mouse_actions, nearest_segment_within_remove_radius,
        next_facility_definition_id, ray_to_world_pos, read_road_command_results,
        update_cursor_from_camera, within_remove_radius,
    };

    #[derive(Resource, Default)]
    struct SeenCommands(Vec<RoadCommand>);

    #[derive(Resource, Default)]
    struct SeenResults(Vec<RoadCommandResult>);

    #[derive(Resource, Default)]
    struct SeenZoneCommands(Vec<ZoneCommand>);

    #[derive(Resource, Default)]
    struct SeenFacilityCommands(Vec<FacilityCommand>);

    fn capture_commands(mut reader: MessageReader<RoadCommand>, mut seen: ResMut<SeenCommands>) {
        seen.0.extend(reader.read().copied());
    }

    fn capture_results(
        mut reader: MessageReader<RoadCommandResult>,
        mut seen: ResMut<SeenResults>,
    ) {
        seen.0.extend(reader.read().cloned());
    }

    fn capture_zone_commands(
        mut reader: MessageReader<ZoneCommand>,
        mut seen: ResMut<SeenZoneCommands>,
    ) {
        seen.0.extend(reader.read().copied());
    }

    fn capture_facility_commands(
        mut reader: MessageReader<FacilityCommand>,
        mut seen: ResMut<SeenFacilityCommands>,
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
    fn losing_the_pointer_cancels_a_zone_drag_but_keeps_a_road_start() {
        let run = |mode: super::RoadToolMode| {
            let mut app = App::new();
            app.add_message::<super::ZoneCommand>();
            app.insert_resource(ButtonInput::<MouseButton>::default());
            let mut state = super::RoadToolState {
                mode,
                ..Default::default()
            };
            state.start = Some(WorldPos::new(0, 0, 0));
            state.zone_drag_start = Some(super::CellId::new(0, 0));
            state.cursor = None;
            app.insert_resource(state);
            app.add_systems(Update, super::handle_zone_mouse_actions);
            app.update();
            let state = app.world().resource::<super::RoadToolState>();
            (state.start.is_some(), state.zone_drag_start.is_some())
        };

        assert_eq!(run(super::RoadToolMode::ZoneClear), (true, false));
        assert_eq!(run(super::RoadToolMode::Build), (true, true));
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
    fn zone_drag_release_emits_exactly_one_rectangle_command() {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        app.init_resource::<RoadToolState>();
        app.init_resource::<ButtonInput<MouseButton>>();
        app.init_resource::<SeenZoneCommands>();
        app.add_systems(
            Update,
            (handle_zone_mouse_actions, capture_zone_commands).chain(),
        );
        {
            let mut state = app.world_mut().resource_mut::<RoadToolState>();
            state.mode = RoadToolMode::ZoneResidential;
            state.zone_density = ZoneDensity::High;
            state.cursor = Some(WorldPos::new(-1, 0, 8_001));
        }
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.world_mut().run_schedule(Update);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        assert!(app.world().resource::<SeenZoneCommands>().0.is_empty());

        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.world_mut().resource_mut::<RoadToolState>().cursor =
            Some(WorldPos::new(16_001, 0, 24_001));
        app.world_mut().run_schedule(Update);

        let commands = &app.world().resource::<SeenZoneCommands>().0;
        assert_eq!(commands.len(), 1);
        assert!(matches!(
            commands[0],
            ZoneCommand::SetZone {
                id,
                from,
                to,
                category: ZoneCategory::Residential,
                density: ZoneDensity::High,
            } if id == ZoneCommandId::new(1)
                && from == CellId::new(-1, 1)
                && to == CellId::new(2, 3)
        ));
    }

    #[test]
    fn cancelling_zone_drag_emits_no_command() {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        app.init_resource::<RoadToolState>();
        app.init_resource::<ButtonInput<MouseButton>>();
        app.init_resource::<SeenZoneCommands>();
        app.add_systems(
            Update,
            (handle_zone_mouse_actions, capture_zone_commands).chain(),
        );
        {
            let mut state = app.world_mut().resource_mut::<RoadToolState>();
            state.mode = RoadToolMode::ZoneClear;
            state.cursor = Some(WorldPos::new(0, 0, 0));
        }
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.world_mut().run_schedule(Update);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .release(MouseButton::Left);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Right);
        app.world_mut().run_schedule(Update);

        assert!(
            app.world()
                .resource::<RoadToolState>()
                .zone_drag_start
                .is_none()
        );
        assert!(app.world().resource::<SeenZoneCommands>().0.is_empty());
    }

    #[test]
    fn command_ids_increase_monotonically() {
        let mut state = RoadToolState::default();
        assert_eq!(state.allocate_command_id().unwrap().get(), 1);
        assert_eq!(state.allocate_command_id().unwrap().get(), 2);
        assert_eq!(state.allocate_command_id().unwrap().get(), 3);
    }

    #[test]
    fn facility_shortcut_and_tab_cycle_catalog_ids_in_sorted_order() {
        let mut app = App::new();
        app.init_resource::<RoadToolState>();
        app.init_resource::<ButtonInput<KeyCode>>();
        app.insert_resource(
            parse_facility_catalog(include_str!("../../../assets/services/facilities.ron"))
                .unwrap(),
        );
        app.add_systems(Update, handle_tool_shortcuts);

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Digit7);
        app.update();
        {
            let state = app.world().resource::<RoadToolState>();
            assert_eq!(state.mode, RoadToolMode::FacilityPlace);
            assert_eq!(state.selected_facility_id.as_deref(), Some("clinic"));
        }

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Tab);
        app.update();
        assert_eq!(
            app.world()
                .resource::<RoadToolState>()
                .selected_facility_id
                .as_deref(),
            Some("electricity_plant")
        );

        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .clear();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Digit8);
        app.update();
        assert_eq!(
            app.world().resource::<RoadToolState>().mode,
            RoadToolMode::FacilityRemove
        );
    }

    #[test]
    fn facility_tab_wraps_to_first_definition() {
        let catalog =
            parse_facility_catalog(include_str!("../../../assets/services/facilities.ron"))
                .unwrap();
        assert_eq!(
            next_facility_definition_id(&catalog, Some("water_plant")).as_deref(),
            Some("clinic")
        );
    }

    #[test]
    fn facility_placement_click_emits_correlated_command() {
        let mut app = App::new();
        let state = RoadToolState {
            mode: RoadToolMode::FacilityPlace,
            selected_facility_id: Some("electricity_plant".to_owned()),
            cursor: Some(WorldPos::new(4_000, 0, 20_000)),
            ..Default::default()
        };
        app.insert_resource(state);
        app.init_resource::<ButtonInput<MouseButton>>();
        app.add_message::<FacilityCommand>();
        app.init_resource::<SeenFacilityCommands>();
        app.add_systems(
            Update,
            (handle_facility_mouse_actions, capture_facility_commands).chain(),
        );
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);

        app.update();

        let commands = &app.world().resource::<SeenFacilityCommands>().0;
        assert_eq!(commands.len(), 1);
        assert!(matches!(
            &commands[0],
            FacilityCommand::Place {
                id,
                cell,
                definition_id,
            } if *id == FacilityCommandId::new(1)
                && *cell == CellId::new(0, 2)
                && definition_id == "electricity_plant"
        ));
        let state = app.world().resource::<RoadToolState>();
        assert_eq!(
            state.latest_facility_command_id,
            Some(FacilityCommandId::new(1))
        );
        assert!(state.latest_facility_result.is_none());
    }

    #[test]
    fn facility_click_over_hud_does_not_emit_a_command() {
        let mut app = App::new();
        let state = RoadToolState {
            mode: RoadToolMode::FacilityPlace,
            selected_facility_id: Some("clinic".to_owned()),
            cursor: Some(WorldPos::new(4_000, 0, 20_000)),
            ..Default::default()
        };
        app.insert_resource(state);
        app.init_resource::<ButtonInput<MouseButton>>();
        app.add_message::<FacilityCommand>();
        app.init_resource::<SeenFacilityCommands>();
        app.world_mut().spawn((Node::default(), Hovered(true)));
        app.add_systems(
            Update,
            (handle_facility_mouse_actions, capture_facility_commands).chain(),
        );
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);

        app.update();

        assert!(app.world().resource::<SeenFacilityCommands>().0.is_empty());
        assert!(
            app.world()
                .resource::<RoadToolState>()
                .latest_facility_command_id
                .is_none()
        );
    }

    #[test]
    fn facility_preview_requires_zoneable_unoccupied_cell_and_known_definition() {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        app.insert_resource(
            parse_facility_catalog(include_str!("../../../assets/services/facilities.ron"))
                .unwrap(),
        );
        app.world_mut().write_message(RoadCommand::BuildStraight {
            id: RoadCommandId::new(1),
            start: WorldPos::new(-40_000, 0, 0),
            end: WorldPos::new(40_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        app.world_mut().run_schedule(FixedUpdate);

        let cell = CellId::new(0, 2);
        let world = app.world();
        let resources = FacilityPreviewResources {
            catalog: Some(world.resource::<crate::simulation::facility::FacilityCatalog>()),
            roads: world.resource::<RoadNetwork>(),
            zones: world.resource::<crate::simulation::zoning::ZoningState>(),
            buildings: world.resource::<crate::simulation::building::BuildingState>(),
            facilities: world.resource::<crate::simulation::facility::FacilityState>(),
        };
        let valid = facility_cell_is_valid(
            RoadToolMode::FacilityPlace,
            cell,
            Some("electricity_plant"),
            resources,
        );
        assert!(valid);

        let invalid_definition = facility_cell_is_valid(
            RoadToolMode::FacilityPlace,
            cell,
            Some("not_in_catalog"),
            resources,
        );
        assert!(!invalid_definition);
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
