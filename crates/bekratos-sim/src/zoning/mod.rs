//! Authoritative integer-grid zoning and incremental road reconciliation.

use std::collections::{BTreeMap, BTreeSet};

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::message::{Message, MessageReader, MessageWriter, Messages};
use bevy_ecs::prelude::{Res, ResMut, Resource};
use bevy_ecs::schedule::IntoScheduleConfigs;
use serde::{Deserialize, Serialize};

use crate::building::BuildingState;
use crate::facility::FacilityState;
use crate::road::{RoadNetwork, SegmentId, WorldPos};
use crate::schedule::SimulationSet;

pub const CELL_SIZE_MM: i64 = 8_000;
pub const ROAD_HALF_WIDTH_MM: i64 = 2_000;
pub const ZONE_FRONTAGE_RADIUS_MM: i64 = 24_000;
pub const MAX_ZONE_COMMAND_CELLS: u64 = 1_024;
const CANDIDATE_PADDING_MM: i64 = ZONE_FRONTAGE_RADIUS_MM + CELL_SIZE_MM / 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellId {
    pub x: i64,
    pub z: i64,
}

impl CellId {
    pub const fn new(x: i64, z: i64) -> Self {
        Self { x, z }
    }

    pub fn from_world_position(position: WorldPos) -> Self {
        Self {
            x: position.x.div_euclid(CELL_SIZE_MM),
            z: position.z.div_euclid(CELL_SIZE_MM),
        }
    }

    pub fn is_within_world_bounds(self) -> bool {
        (-2_000..=1_999).contains(&self.x) && (-2_000..=1_999).contains(&self.z)
    }

    fn bounds(self) -> (i128, i128, i128, i128) {
        let min_x = i128::from(self.x) * i128::from(CELL_SIZE_MM);
        let min_z = i128::from(self.z) * i128::from(CELL_SIZE_MM);
        (
            min_x,
            min_z,
            min_x + i128::from(CELL_SIZE_MM),
            min_z + i128::from(CELL_SIZE_MM),
        )
    }

    fn center(self) -> WorldPos {
        WorldPos::new(
            self.x * CELL_SIZE_MM + CELL_SIZE_MM / 2,
            0,
            self.z * CELL_SIZE_MM + CELL_SIZE_MM / 2,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneCategory {
    Residential,
    Commercial,
    Industrial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoneDensity {
    Low,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zone {
    pub category: ZoneCategory,
    pub density: ZoneDensity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ZoneCommandId(u64);

impl ZoneCommandId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneCommand {
    SetZone {
        id: ZoneCommandId,
        from: CellId,
        to: CellId,
        category: ZoneCategory,
        density: ZoneDensity,
    },
    ClearZone {
        id: ZoneCommandId,
        from: CellId,
        to: CellId,
    },
}

impl ZoneCommand {
    pub const fn id(self) -> ZoneCommandId {
        match self {
            Self::SetZone { id, .. } | Self::ClearZone { id, .. } => id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoneCommandError {
    TooLarge,
    NoEligibleCells,
    NothingToClear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ZoneCommandOutcome {
    Set { changed_cells: Vec<CellId> },
    Cleared { changed_cells: Vec<CellId> },
}

#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct ZoneCommandResult {
    pub command_id: ZoneCommandId,
    pub result: Result<ZoneCommandOutcome, ZoneCommandError>,
}

#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellChanged(pub CellId);

#[derive(Resource, Debug, Default)]
pub struct ZoningState {
    zones: BTreeMap<CellId, Zone>,
    segment_snapshot: BTreeMap<SegmentId, (WorldPos, WorldPos)>,
    synced_revision: Option<u64>,
}

impl ZoningState {
    pub(crate) fn persistence_snapshot(&self) -> Vec<(CellId, Zone)> {
        self.zones
            .iter()
            .map(|(cell, zone)| (*cell, *zone))
            .collect()
    }

    pub(crate) fn from_persistence_snapshot(
        records: Vec<(CellId, Zone)>,
        roads: &RoadNetwork,
    ) -> Result<Self, String> {
        let mut zones = BTreeMap::new();
        for (cell, zone) in records {
            if !cell.is_within_world_bounds() {
                return Err(format!(
                    "zone cell ({}, {}) is outside world bounds",
                    cell.x, cell.z
                ));
            }
            if zones.insert(cell, zone).is_some() {
                return Err(format!("duplicate zone cell ({}, {})", cell.x, cell.z));
            }
        }
        let cells = zones.keys().copied().collect::<Vec<_>>();
        let valid = zoneable_subset(&cells, roads);
        if valid.len() != zones.len() {
            return Err(
                "one or more saved zones violate road frontage or clearance rules".to_owned(),
            );
        }

        let segment_snapshot = roads
            .segments()
            .map(|segment| {
                let start = roads
                    .node(segment.start_node())
                    .expect("road segment start node must exist")
                    .position();
                let end = roads
                    .node(segment.end_node())
                    .expect("road segment end node must exist")
                    .position();
                (segment.id(), (start, end))
            })
            .collect();

        Ok(Self {
            zones,
            segment_snapshot,
            synced_revision: Some(roads.revision()),
        })
    }

    pub fn zones(&self) -> &BTreeMap<CellId, Zone> {
        &self.zones
    }

    pub fn zone(&self, cell: CellId) -> Option<Zone> {
        self.zones.get(&cell).copied()
    }

    pub fn zone_count(&self) -> usize {
        self.zones.len()
    }
}

/// Tests whether a cell satisfies both road-clearance and road-frontage constraints.
pub fn can_zone(cell: CellId, roads: &RoadNetwork) -> bool {
    zoneable(cell, &road_spans_near(roads, cell, cell))
}

/// Zoneable cells of an inclusive rectangle, for previews. Unlike calling [`can_zone`] per cell,
/// this scans the road network once. Returns `None` above the per-command cell limit.
/// Checks a set of sparse cells against one shared road-span collection.
pub(crate) fn zoneable_subset(cells: &[CellId], roads: &RoadNetwork) -> BTreeSet<CellId> {
    let cells = cells.iter().copied().collect::<BTreeSet<_>>();
    if cells.is_empty() {
        return BTreeSet::new();
    }

    let mut frontage = BTreeSet::new();
    let mut blocked = BTreeSet::new();
    let padding = i128::from(CANDIDATE_PADDING_MM);
    let size = i128::from(CELL_SIZE_MM);

    // Visit each road once, then inspect only facility cells in its expanded cell bounds.
    for segment in roads.segments() {
        let start = roads
            .node(segment.start_node())
            .expect("road segment start node must exist")
            .position();
        let end = roads
            .node(segment.end_node())
            .expect("road segment end node must exist")
            .position();
        let min_x = ((i128::from(start.x.min(end.x)) - padding).div_euclid(size))
            .clamp(-2_000, 1_999) as i64;
        let max_x = ((i128::from(start.x.max(end.x)) + padding).div_euclid(size))
            .clamp(-2_000, 1_999) as i64;
        let min_z = ((i128::from(start.z.min(end.z)) - padding).div_euclid(size))
            .clamp(-2_000, 1_999) as i64;
        let max_z = ((i128::from(start.z.max(end.z)) + padding).div_euclid(size))
            .clamp(-2_000, 1_999) as i64;
        if min_x > max_x || min_z > max_z {
            continue;
        }

        let lower = CellId::new(min_x, i64::MIN);
        let upper = CellId::new(max_x, i64::MAX);
        for cell in cells.range(lower..=upper) {
            if !(min_z..=max_z).contains(&cell.z) || blocked.contains(cell) {
                continue;
            }
            if segment_square_within_radius(start, end, *cell, ROAD_HALF_WIDTH_MM) {
                blocked.insert(*cell);
                frontage.remove(cell);
            } else if point_within_segment_radius(
                cell.center(),
                start,
                end,
                ZONE_FRONTAGE_RADIUS_MM,
            ) {
                frontage.insert(*cell);
            }
        }
    }

    cells
        .into_iter()
        .filter(|cell| {
            cell.is_within_world_bounds() && frontage.contains(cell) && !blocked.contains(cell)
        })
        .collect()
}

pub fn zoneable_cells(from: CellId, to: CellId, roads: &RoadNetwork) -> Option<Vec<CellId>> {
    let min = CellId::new(from.x.min(to.x), from.z.min(to.z));
    let max = CellId::new(from.x.max(to.x), from.z.max(to.z));
    let side = |low: i64, high: i64| (i128::from(high) - i128::from(low) + 1) as u128;
    if side(min.x, max.x).saturating_mul(side(min.z, max.z)) > MAX_ZONE_COMMAND_CELLS as u128 {
        return None;
    }

    let spans = road_spans_near(roads, min, max);
    Some(
        (min.x..=max.x)
            .flat_map(|x| (min.z..=max.z).map(move |z| CellId::new(x, z)))
            .filter(|&cell| zoneable(cell, &spans))
            .collect(),
    )
}

type RoadSpan = (WorldPos, WorldPos);

/// Whether a span's bounding box comes within the frontage radius of the box spanned by two cells.
/// A span outside it can neither block a cell in that box nor give it frontage.
fn span_reaches((start, end): RoadSpan, min: CellId, max: CellId) -> bool {
    let reach = i128::from(ZONE_FRONTAGE_RADIUS_MM);
    let (min_x, min_z, _, _) = min.bounds();
    let (_, _, max_x, max_z) = max.bounds();

    i128::from(start.x.max(end.x)) >= min_x - reach
        && i128::from(start.x.min(end.x)) <= max_x + reach
        && i128::from(start.z.max(end.z)) >= min_z - reach
        && i128::from(start.z.min(end.z)) <= max_z + reach
}

/// Collects, in one pass over the network, every segment that can affect the cells `min..=max`.
fn road_spans_near(roads: &RoadNetwork, min: CellId, max: CellId) -> Vec<RoadSpan> {
    roads
        .segments()
        .map(|segment| {
            let position = |id| {
                roads
                    .node(id)
                    .expect("road segment node must exist")
                    .position()
            };
            (position(segment.start_node()), position(segment.end_node()))
        })
        .filter(|&span| span_reaches(span, min, max))
        .collect()
}

fn zoneable(cell: CellId, spans: &[RoadSpan]) -> bool {
    if !cell.is_within_world_bounds() {
        return false;
    }

    let center = cell.center();
    let mut has_frontage = false;
    for &(start, end) in spans {
        if !span_reaches((start, end), cell, cell) {
            continue;
        }
        if segment_square_within_radius(start, end, cell, ROAD_HALF_WIDTH_MM) {
            return false;
        }
        if point_within_segment_radius(center, start, end, ZONE_FRONTAGE_RADIUS_MM) {
            has_frontage = true;
        }
    }
    has_frontage
}

pub(super) struct ZoningPlugin;

impl Plugin for ZoningPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ZoningState>()
            .init_resource::<Messages<ZoneCommand>>()
            .add_message::<ZoneCommandResult>()
            .add_message::<CellChanged>()
            .add_systems(
                FixedUpdate,
                reconcile_road_zoning
                    .after(crate::road::plan::process_road_commands)
                    .in_set(SimulationSet::ApplyCommands),
            )
            .add_systems(
                FixedUpdate,
                process_zone_commands
                    .after(reconcile_road_zoning)
                    .in_set(SimulationSet::ApplyCommands),
            )
            .add_systems(
                FixedUpdate,
                update_zone_command_messages
                    .after(process_zone_commands)
                    .in_set(SimulationSet::ApplyCommands),
            );
    }
}

fn update_zone_command_messages(mut commands: ResMut<Messages<ZoneCommand>>) {
    commands.update();
}

pub(crate) fn process_zone_commands(
    mut commands: MessageReader<ZoneCommand>,
    mut results: MessageWriter<ZoneCommandResult>,
    mut changed: MessageWriter<CellChanged>,
    roads: Res<RoadNetwork>,
    mut state: ResMut<ZoningState>,
    mut buildings: ResMut<BuildingState>,
    facilities: Res<FacilityState>,
) {
    for command in commands.read().copied() {
        let mut changed_cells = Vec::new();
        let result = apply_zone_command(
            command,
            &roads,
            &mut state,
            &mut buildings,
            &facilities,
            &mut changed_cells,
        );
        for cell in changed_cells {
            changed.write(CellChanged(cell));
        }
        results.write(ZoneCommandResult {
            command_id: command.id(),
            result,
        });
    }
}

fn apply_zone_command(
    command: ZoneCommand,
    roads: &RoadNetwork,
    state: &mut ZoningState,
    buildings: &mut BuildingState,
    facilities: &FacilityState,
    changed: &mut Vec<CellId>,
) -> Result<ZoneCommandOutcome, ZoneCommandError> {
    let (from, to) = match command {
        ZoneCommand::SetZone { from, to, .. } | ZoneCommand::ClearZone { from, to, .. } => {
            (from, to)
        }
    };
    let min_x = from.x.min(to.x);
    let max_x = from.x.max(to.x);
    let min_z = from.z.min(to.z);
    let max_z = from.z.max(to.z);
    let width = (i128::from(max_x) - i128::from(min_x) + 1) as u128;
    let height = (i128::from(max_z) - i128::from(min_z) + 1) as u128;
    if width.saturating_mul(height) > u128::from(MAX_ZONE_COMMAND_CELLS) {
        return Err(ZoneCommandError::TooLarge);
    }

    let mut changed_cells = Vec::new();
    match command {
        ZoneCommand::SetZone {
            category, density, ..
        } => {
            let zone = Zone { category, density };
            let spans =
                road_spans_near(roads, CellId::new(min_x, min_z), CellId::new(max_x, max_z));
            for x in min_x..=max_x {
                for z in min_z..=max_z {
                    let cell = CellId::new(x, z);
                    if !zoneable(cell, &spans)
                        || facilities.contains(cell)
                        || state.zones.get(&cell) == Some(&zone)
                    {
                        continue;
                    }
                    state.zones.insert(cell, zone);
                    buildings.on_zone_changed(cell, true);
                    changed_cells.push(cell);
                    changed.push(cell);
                }
            }
            if changed_cells.is_empty() {
                Err(ZoneCommandError::NoEligibleCells)
            } else {
                Ok(ZoneCommandOutcome::Set { changed_cells })
            }
        }
        ZoneCommand::ClearZone { .. } => {
            for x in min_x..=max_x {
                for z in min_z..=max_z {
                    let cell = CellId::new(x, z);
                    let zone_removed = state.zones.remove(&cell).is_some();
                    let building_changed = buildings.on_zone_changed(cell, false);
                    if zone_removed || building_changed {
                        changed_cells.push(cell);
                        changed.push(cell);
                    }
                }
            }
            if changed_cells.is_empty() {
                Err(ZoneCommandError::NothingToClear)
            } else {
                Ok(ZoneCommandOutcome::Cleared { changed_cells })
            }
        }
    }
}

fn reconcile_road_zoning(
    roads: Res<RoadNetwork>,
    mut state: ResMut<ZoningState>,
    mut buildings: ResMut<BuildingState>,
    mut changed: MessageWriter<CellChanged>,
) {
    // Read first: borrowing `ZoningState` mutably would mark it changed on every tick.
    if state.synced_revision == Some(roads.revision()) {
        return;
    }
    for cell in reconcile_road_zoning_state(&roads, &mut state) {
        buildings.on_zone_changed(cell, false);
        changed.write(CellChanged(cell));
    }
}

fn reconcile_road_zoning_state(roads: &RoadNetwork, state: &mut ZoningState) -> Vec<CellId> {
    let revision = roads.revision();
    if state.synced_revision == Some(revision) {
        return Vec::new();
    }

    let current = roads
        .segments()
        .map(|segment| {
            let start = roads
                .node(segment.start_node())
                .expect("road segment start node must exist")
                .position();
            let end = roads
                .node(segment.end_node())
                .expect("road segment end node must exist")
                .position();
            (segment.id(), (start, end))
        })
        .collect::<BTreeMap<_, _>>();

    let changed_ids = state
        .segment_snapshot
        .keys()
        .chain(current.keys())
        .copied()
        .collect::<BTreeSet<_>>();

    let mut candidates = BTreeSet::new();
    for id in changed_ids {
        let old = state.segment_snapshot.get(&id);
        let new = current.get(&id);
        if old == new {
            continue;
        }
        if let Some(&(start, end)) = old {
            collect_zoned_candidates(&state.zones, start, end, &mut candidates);
        }
        if let Some(&(start, end)) = new {
            collect_zoned_candidates(&state.zones, start, end, &mut candidates);
        }
    }

    let mut removed = Vec::new();
    // One pass over the network for all candidates, not one pass per candidate.
    let spans = match candidates
        .iter()
        .copied()
        .reduce(|bounds: CellId, cell| CellId::new(bounds.x.min(cell.x), bounds.z.min(cell.z)))
    {
        Some(min) => {
            let max = candidates.iter().fold(min, |bounds, cell| {
                CellId::new(bounds.x.max(cell.x), bounds.z.max(cell.z))
            });
            road_spans_near(roads, min, max)
        }
        None => Vec::new(),
    };
    for cell in candidates {
        if !zoneable(cell, &spans) && state.zones.remove(&cell).is_some() {
            removed.push(cell);
        }
    }

    state.segment_snapshot = current;
    state.synced_revision = Some(revision);
    removed
}

fn collect_zoned_candidates(
    zones: &BTreeMap<CellId, Zone>,
    start: WorldPos,
    end: WorldPos,
    candidates: &mut BTreeSet<CellId>,
) {
    let padding = i128::from(CANDIDATE_PADDING_MM);
    let size = i128::from(CELL_SIZE_MM);
    let min_x =
        ((i128::from(start.x.min(end.x)) - padding).div_euclid(size)).clamp(-2_000, 1_999) as i64;
    let max_x =
        ((i128::from(start.x.max(end.x)) + padding).div_euclid(size)).clamp(-2_000, 1_999) as i64;
    let min_z =
        ((i128::from(start.z.min(end.z)) - padding).div_euclid(size)).clamp(-2_000, 1_999) as i64;
    let max_z =
        ((i128::from(start.z.max(end.z)) + padding).div_euclid(size)).clamp(-2_000, 1_999) as i64;

    if min_x > max_x || min_z > max_z {
        return;
    }

    let lower = CellId::new(min_x, i64::MIN);
    let upper = CellId::new(max_x, i64::MAX);
    for cell in zones.range(lower..=upper).map(|(cell, _)| *cell) {
        if (min_z..=max_z).contains(&cell.z) {
            candidates.insert(cell);
        }
    }
}

fn point_within_segment_radius(
    point: WorldPos,
    start: WorldPos,
    end: WorldPos,
    radius_mm: i64,
) -> bool {
    let dx = i128::from(end.x) - i128::from(start.x);
    let dz = i128::from(end.z) - i128::from(start.z);
    let px = i128::from(point.x) - i128::from(start.x);
    let pz = i128::from(point.z) - i128::from(start.z);
    let length_squared = dx * dx + dz * dz;
    let radius_squared = i128::from(radius_mm).pow(2);
    if length_squared == 0 {
        return px * px + pz * pz <= radius_squared;
    }
    let dot = px * dx + pz * dz;
    if dot <= 0 {
        return px * px + pz * pz <= radius_squared;
    }
    if dot >= length_squared {
        let ex = i128::from(point.x) - i128::from(end.x);
        let ez = i128::from(point.z) - i128::from(end.z);
        return ex * ex + ez * ez <= radius_squared;
    }
    let cross = dx * pz - dz * px;
    cross * cross <= radius_squared * length_squared
}

fn segment_square_within_radius(
    start: WorldPos,
    end: WorldPos,
    cell: CellId,
    radius_mm: i64,
) -> bool {
    let (min_x, min_z, max_x, max_z) = cell.bounds();
    let inside = |point: WorldPos| {
        let x = i128::from(point.x);
        let z = i128::from(point.z);
        x >= min_x && x <= max_x && z >= min_z && z <= max_z
    };
    if inside(start)
        || inside(end)
        || segment_intersects_square(start, end, min_x, min_z, max_x, max_z)
    {
        return true;
    }
    if point_rectangle_within_radius(start, min_x, min_z, max_x, max_z, radius_mm)
        || point_rectangle_within_radius(end, min_x, min_z, max_x, max_z, radius_mm)
    {
        return true;
    }
    let corners = [
        WorldPos::new(min_x as i64, 0, min_z as i64),
        WorldPos::new(min_x as i64, 0, max_z as i64),
        WorldPos::new(max_x as i64, 0, min_z as i64),
        WorldPos::new(max_x as i64, 0, max_z as i64),
    ];
    corners
        .into_iter()
        .any(|corner| point_within_segment_radius(corner, start, end, radius_mm))
}

fn point_rectangle_within_radius(
    point: WorldPos,
    min_x: i128,
    min_z: i128,
    max_x: i128,
    max_z: i128,
    radius_mm: i64,
) -> bool {
    let x = i128::from(point.x);
    let z = i128::from(point.z);
    let dx = if x < min_x {
        min_x - x
    } else if x > max_x {
        x - max_x
    } else {
        0
    };
    let dz = if z < min_z {
        min_z - z
    } else if z > max_z {
        z - max_z
    } else {
        0
    };
    dx * dx + dz * dz <= i128::from(radius_mm).pow(2)
}

fn segment_intersects_square(
    start: WorldPos,
    end: WorldPos,
    min_x: i128,
    min_z: i128,
    max_x: i128,
    max_z: i128,
) -> bool {
    let corners = [
        WorldPos::new(min_x as i64, 0, min_z as i64),
        WorldPos::new(max_x as i64, 0, min_z as i64),
        WorldPos::new(max_x as i64, 0, max_z as i64),
        WorldPos::new(min_x as i64, 0, max_z as i64),
    ];
    corners.iter().enumerate().any(|(index, corner)| {
        segments_intersect(start, end, *corner, corners[(index + 1) % corners.len()])
    })
}

fn segments_intersect(a: WorldPos, b: WorldPos, c: WorldPos, d: WorldPos) -> bool {
    fn orient(a: WorldPos, b: WorldPos, c: WorldPos) -> i128 {
        (i128::from(b.x) - i128::from(a.x)) * (i128::from(c.z) - i128::from(a.z))
            - (i128::from(b.z) - i128::from(a.z)) * (i128::from(c.x) - i128::from(a.x))
    }
    fn on_segment(p: WorldPos, a: WorldPos, b: WorldPos) -> bool {
        orient(a, b, p) == 0
            && (a.x.min(b.x)..=a.x.max(b.x)).contains(&p.x)
            && (a.z.min(b.z)..=a.z.max(b.z)).contains(&p.z)
    }
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    if o1 == 0 && on_segment(c, a, b) {
        return true;
    }
    if o2 == 0 && on_segment(d, a, b) {
        return true;
    }
    if o3 == 0 && on_segment(a, c, d) {
        return true;
    }
    if o4 == 0 && on_segment(b, c, d) {
        return true;
    }
    (o1 < 0 && o2 > 0 || o1 > 0 && o2 < 0) && (o3 < 0 && o4 > 0 || o3 > 0 && o4 < 0)
}

#[cfg(test)]
mod tests {
    use bevy_app::{App, FixedUpdate};
    use bevy_ecs::message::Messages;

    use super::*;
    use crate::road::{RoadCommand, RoadCommandId, RoadTypeId};
    use crate::schedule::{SimulationClock, SimulationRunning};

    fn build_road(network: &mut RoadNetwork, id: u64, start: WorldPos, end: WorldPos) {
        let command = RoadCommand::BuildStraight {
            id: RoadCommandId::new(id),
            start,
            end,
            road_type: RoadTypeId::new(1),
        };
        let plan = network.plan(command).expect("test road should plan");
        network.apply(plan).expect("test road should apply");
    }

    // Independent exact oracle: use rational squared-distance identities and edge
    // intersection checks. It deliberately does not call production geometry helpers.
    fn oracle_orientation(a: WorldPos, b: WorldPos, c: WorldPos) -> i128 {
        (i128::from(b.x) - i128::from(a.x)) * (i128::from(c.z) - i128::from(a.z))
            - (i128::from(b.z) - i128::from(a.z)) * (i128::from(c.x) - i128::from(a.x))
    }

    fn oracle_on_segment(point: WorldPos, a: WorldPos, b: WorldPos) -> bool {
        oracle_orientation(a, b, point) == 0
            && point.x >= a.x.min(b.x)
            && point.x <= a.x.max(b.x)
            && point.z >= a.z.min(b.z)
            && point.z <= a.z.max(b.z)
    }

    fn oracle_segments_intersect(a: WorldPos, b: WorldPos, c: WorldPos, d: WorldPos) -> bool {
        let ab_c = oracle_orientation(a, b, c);
        let ab_d = oracle_orientation(a, b, d);
        let cd_a = oracle_orientation(c, d, a);
        let cd_b = oracle_orientation(c, d, b);
        (ab_c == 0 && oracle_on_segment(c, a, b))
            || (ab_d == 0 && oracle_on_segment(d, a, b))
            || (cd_a == 0 && oracle_on_segment(a, c, d))
            || (cd_b == 0 && oracle_on_segment(b, c, d))
            || ((ab_c < 0 && ab_d > 0 || ab_c > 0 && ab_d < 0)
                && (cd_a < 0 && cd_b > 0 || cd_a > 0 && cd_b < 0))
    }

    fn oracle_point_segment_within_radius(
        point: WorldPos,
        start: WorldPos,
        end: WorldPos,
        radius: i64,
    ) -> bool {
        let vx = i128::from(end.x) - i128::from(start.x);
        let vz = i128::from(end.z) - i128::from(start.z);
        let wx = i128::from(point.x) - i128::from(start.x);
        let wz = i128::from(point.z) - i128::from(start.z);
        let length2 = vx * vx + vz * vz;
        let radius2 = i128::from(radius) * i128::from(radius);
        if length2 == 0 {
            return wx * wx + wz * wz <= radius2;
        }
        let projection = wx * vx + wz * vz;
        if projection <= 0 {
            return wx * wx + wz * wz <= radius2;
        }
        if projection >= length2 {
            let ex = i128::from(point.x) - i128::from(end.x);
            let ez = i128::from(point.z) - i128::from(end.z);
            return ex * ex + ez * ez <= radius2;
        }

        // For an interior projection, |w|² - dot(w,v)² / |v|² is the
        // squared perpendicular distance. Cross multiplication keeps it exact.
        (wx * wx + wz * wz) * length2 - projection * projection <= radius2 * length2
    }

    fn oracle_point_rectangle_within_radius(
        point: WorldPos,
        min_x: i128,
        min_z: i128,
        max_x: i128,
        max_z: i128,
        radius: i64,
    ) -> bool {
        let px = i128::from(point.x);
        let pz = i128::from(point.z);
        let dx = (min_x - px).max(0).max(px - max_x);
        let dz = (min_z - pz).max(0).max(pz - max_z);
        let r = i128::from(radius);
        dx * dx + dz * dz <= r * r
    }

    fn oracle_segment_square_within_radius(
        start: WorldPos,
        end: WorldPos,
        cell: CellId,
        radius: i64,
    ) -> bool {
        let min_x = i128::from(cell.x) * i128::from(CELL_SIZE_MM);
        let min_z = i128::from(cell.z) * i128::from(CELL_SIZE_MM);
        let max_x = min_x + i128::from(CELL_SIZE_MM);
        let max_z = min_z + i128::from(CELL_SIZE_MM);
        let corners = [
            WorldPos::new(min_x as i64, 0, min_z as i64),
            WorldPos::new(max_x as i64, 0, min_z as i64),
            WorldPos::new(max_x as i64, 0, max_z as i64),
            WorldPos::new(min_x as i64, 0, max_z as i64),
        ];
        let inside = |point: WorldPos| {
            i128::from(point.x) >= min_x
                && i128::from(point.x) <= max_x
                && i128::from(point.z) >= min_z
                && i128::from(point.z) <= max_z
        };
        if inside(start) || inside(end) {
            return true;
        }
        for index in 0..corners.len() {
            if oracle_segments_intersect(
                start,
                end,
                corners[index],
                corners[(index + 1) % corners.len()],
            ) {
                return true;
            }
        }
        if oracle_point_rectangle_within_radius(start, min_x, min_z, max_x, max_z, radius)
            || oracle_point_rectangle_within_radius(end, min_x, min_z, max_x, max_z, radius)
        {
            return true;
        }
        corners
            .into_iter()
            .any(|corner| oracle_point_segment_within_radius(corner, start, end, radius))
    }

    fn oracle_can_zone(cell: CellId, roads: &RoadNetwork) -> bool {
        if !cell.is_within_world_bounds() {
            return false;
        }
        let center = cell.center();
        let mut frontage = false;
        for segment in roads.segments() {
            let start = roads.node(segment.start_node()).unwrap().position();
            let end = roads.node(segment.end_node()).unwrap().position();
            if oracle_segment_square_within_radius(start, end, cell, ROAD_HALF_WIDTH_MM) {
                return false;
            }
            if oracle_point_segment_within_radius(center, start, end, ZONE_FRONTAGE_RADIUS_MM) {
                frontage = true;
            }
        }
        frontage
    }

    #[test]
    fn batch_eligibility_matches_single_cell_checks() {
        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.world_mut()
            .write_message(crate::road::RoadCommand::BuildStraight {
                id: crate::road::RoadCommandId::new(1),
                start: WorldPos::new(-40_000, 0, -3_000),
                end: WorldPos::new(60_000, 0, 41_000),
                road_type: crate::road::RoadTypeId::new(1),
            });
        app.world_mut().run_schedule(bevy_app::FixedUpdate);
        let roads = app.world().resource::<crate::road::RoadNetwork>();

        let batch = super::zoneable_cells(CellId::new(10, 9), CellId::new(-10, -9), roads)
            .expect("rectangle is within the limit");
        let single = (-10..=10)
            .flat_map(|x| (-9..=9).map(move |z| CellId::new(x, z)))
            .filter(|&cell| super::can_zone(cell, roads))
            .collect::<Vec<_>>();
        assert!(!batch.is_empty());
        assert_eq!(batch, single);
        assert!(super::zoneable_cells(CellId::new(0, 0), CellId::new(32, 31), roads).is_none());
    }

    #[test]
    fn negative_world_positions_use_euclidean_division() {
        assert_eq!(
            CellId::from_world_position(WorldPos::new(-1, 0, -1)),
            CellId::new(-1, -1)
        );
        assert_eq!(
            CellId::from_world_position(WorldPos::new(-8_000, 0, -8_000)),
            CellId::new(-1, -1)
        );
        assert_eq!(
            CellId::from_world_position(WorldPos::new(-8_001, 0, -8_001)),
            CellId::new(-2, -2)
        );
    }

    #[test]
    fn cell_id_order_is_x_then_z() {
        let mut cells = vec![CellId::new(2, 0), CellId::new(1, 9), CellId::new(1, -2)];
        cells.sort();
        assert_eq!(
            cells,
            vec![CellId::new(1, -2), CellId::new(1, 9), CellId::new(2, 0)]
        );
    }

    #[test]
    fn cell_clearance_and_frontage_boundaries_are_exact() {
        let mut roads = RoadNetwork::default();
        build_road(
            &mut roads,
            1,
            WorldPos::new(-40_000, 0, 0),
            WorldPos::new(40_000, 0, 0),
        );
        assert!(!can_zone(CellId::new(0, 0), &roads));
        assert!(can_zone(CellId::new(0, 2), &roads));
        assert!(!can_zone(CellId::new(0, 3), &roads));
        assert!(can_zone(CellId::new(0, -3), &roads));
        assert!(!can_zone(CellId::new(0, -4), &roads));
    }

    #[test]
    fn whole_cell_map_bounds_are_inclusive() {
        assert!(CellId::new(-2_000, -2_000).is_within_world_bounds());
        assert!(CellId::new(1_999, 1_999).is_within_world_bounds());
        assert!(!CellId::new(-2_001, 0).is_within_world_bounds());
        assert!(!CellId::new(2_000, 0).is_within_world_bounds());
        assert!(!CellId::new(0, -2_001).is_within_world_bounds());
        assert!(!CellId::new(0, 2_000).is_within_world_bounds());
    }

    #[test]
    fn diagonal_and_finite_endpoint_geometry_are_respected() {
        let mut diagonal = RoadNetwork::default();
        build_road(
            &mut diagonal,
            8,
            WorldPos::new(-40_000, 0, -40_000),
            WorldPos::new(40_000, 0, 40_000),
        );
        assert!(!can_zone(CellId::new(0, 0), &diagonal));
        assert!(can_zone(CellId::new(0, 2), &diagonal));

        let mut finite = RoadNetwork::default();
        build_road(
            &mut finite,
            9,
            WorldPos::new(-8_000, 0, 0),
            WorldPos::new(8_000, 0, 0),
        );
        assert!(!can_zone(CellId::new(-4, 2), &finite));
    }

    #[test]
    fn zone_commands_are_inclusive_and_enforce_1024_cell_limit_atomically() {
        let roads = RoadNetwork::default();
        let mut state = ZoningState::default();
        let mut buildings = BuildingState::default();
        let zone = Zone {
            category: ZoneCategory::Residential,
            density: ZoneDensity::Low,
        };
        state.zones.insert(CellId::new(1, 1), zone);
        state.zones.insert(CellId::new(2, 2), zone);
        let mut changed = Vec::new();

        let result = apply_zone_command(
            ZoneCommand::ClearZone {
                id: ZoneCommandId::new(1),
                from: CellId::new(2, 2),
                to: CellId::new(1, 1),
            },
            &roads,
            &mut state,
            &mut buildings,
            &FacilityState::default(),
            &mut changed,
        );
        assert_eq!(
            result,
            Ok(ZoneCommandOutcome::Cleared {
                changed_cells: vec![CellId::new(1, 1), CellId::new(2, 2)]
            })
        );
        assert_eq!(changed, vec![CellId::new(1, 1), CellId::new(2, 2)]);
        assert!(state.zones.is_empty());

        let accepted = apply_zone_command(
            ZoneCommand::ClearZone {
                id: ZoneCommandId::new(2),
                from: CellId::new(0, 0),
                to: CellId::new(31, 31),
            },
            &roads,
            &mut state,
            &mut buildings,
            &FacilityState::default(),
            &mut changed,
        );
        assert_eq!(accepted, Err(ZoneCommandError::NothingToClear));

        let rejected = apply_zone_command(
            ZoneCommand::ClearZone {
                id: ZoneCommandId::new(3),
                from: CellId::new(0, 0),
                to: CellId::new(1_024, 0),
            },
            &roads,
            &mut state,
            &mut buildings,
            &FacilityState::default(),
            &mut changed,
        );
        assert_eq!(rejected, Err(ZoneCommandError::TooLarge));
        assert!(state.zones.is_empty());
    }

    #[test]
    fn set_and_clear_zone_commands_are_inclusive_and_report_sorted_cells() {
        let mut roads = RoadNetwork::default();
        let mut buildings = BuildingState::default();
        build_road(
            &mut roads,
            20,
            WorldPos::new(-40_000, 0, 0),
            WorldPos::new(40_000, 0, 0),
        );
        let mut state = ZoningState::default();
        let mut changed = Vec::new();
        let command = ZoneCommand::SetZone {
            id: ZoneCommandId::new(40),
            from: CellId::new(1, 2),
            to: CellId::new(0, 2),
            category: ZoneCategory::Industrial,
            density: ZoneDensity::High,
        };

        assert_eq!(
            apply_zone_command(
                command,
                &roads,
                &mut state,
                &mut buildings,
                &FacilityState::default(),
                &mut changed,
            ),
            Ok(ZoneCommandOutcome::Set {
                changed_cells: vec![CellId::new(0, 2), CellId::new(1, 2)],
            })
        );
        assert_eq!(changed, vec![CellId::new(0, 2), CellId::new(1, 2)]);
        assert_eq!(
            state.zone(CellId::new(0, 2)).unwrap().category,
            ZoneCategory::Industrial
        );
        assert_eq!(
            state.zone(CellId::new(1, 2)).unwrap().density,
            ZoneDensity::High
        );

        changed.clear();
        assert_eq!(
            apply_zone_command(
                command,
                &roads,
                &mut state,
                &mut buildings,
                &FacilityState::default(),
                &mut changed,
            ),
            Err(ZoneCommandError::NoEligibleCells)
        );
        assert!(changed.is_empty());

        assert_eq!(
            apply_zone_command(
                ZoneCommand::ClearZone {
                    id: ZoneCommandId::new(41),
                    from: CellId::new(1, 2),
                    to: CellId::new(0, 2),
                },
                &roads,
                &mut state,
                &mut buildings,
                &FacilityState::default(),
                &mut changed,
            ),
            Ok(ZoneCommandOutcome::Cleared {
                changed_cells: vec![CellId::new(0, 2), CellId::new(1, 2)],
            })
        );
        assert!(state.zones.is_empty());
    }

    #[test]
    fn exact_clearance_and_frontage_thresholds_use_closed_integer_boundaries() {
        let cell = CellId::new(0, 2);
        let mut roads = RoadNetwork::default();
        build_road(
            &mut roads,
            1,
            WorldPos::new(-40_000, 0, 14_000),
            WorldPos::new(40_000, 0, 14_000),
        );
        assert!(
            !can_zone(cell, &roads),
            "exactly 2,000 mm clearance must fail"
        );

        let mut roads = RoadNetwork::default();
        build_road(
            &mut roads,
            2,
            WorldPos::new(-40_000, 0, 13_999),
            WorldPos::new(40_000, 0, 13_999),
        );
        assert!(can_zone(cell, &roads), "2,001 mm clearance must pass");

        let mut roads = RoadNetwork::default();
        build_road(
            &mut roads,
            3,
            WorldPos::new(-40_000, 0, 14_001),
            WorldPos::new(40_000, 0, 14_001),
        );
        assert!(!can_zone(cell, &roads), "1,999 mm clearance must fail");

        let mut roads = RoadNetwork::default();
        build_road(
            &mut roads,
            4,
            WorldPos::new(-40_000, 0, -4_000),
            WorldPos::new(40_000, 0, -4_000),
        );
        assert!(
            can_zone(cell, &roads),
            "exactly 24,000 mm frontage must pass"
        );

        let mut roads = RoadNetwork::default();
        build_road(
            &mut roads,
            5,
            WorldPos::new(-40_000, 0, -3_999),
            WorldPos::new(40_000, 0, -3_999),
        );
        assert!(can_zone(cell, &roads), "23,999 mm frontage must pass");

        let mut roads = RoadNetwork::default();
        build_road(
            &mut roads,
            6,
            WorldPos::new(-40_000, 0, -4_001),
            WorldPos::new(40_000, 0, -4_001),
        );
        assert!(!can_zone(cell, &roads), "24,001 mm frontage must fail");
    }

    #[test]
    fn road_commands_are_applied_before_zone_commands_even_while_paused() {
        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(false);
        app.world_mut()
            .write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(70),
                start: WorldPos::new(-40_000, 0, 0),
                end: WorldPos::new(40_000, 0, 0),
                road_type: RoadTypeId::new(1),
            })
            .expect("road command message resource exists");
        app.world_mut()
            .write_message(ZoneCommand::SetZone {
                id: ZoneCommandId::new(71),
                from: CellId::new(0, 2),
                to: CellId::new(0, 2),
                category: ZoneCategory::Residential,
                density: ZoneDensity::Low,
            })
            .expect("zone command message resource exists");

        app.world_mut().run_schedule(FixedUpdate);

        assert_eq!(
            app.world()
                .resource::<ZoningState>()
                .zone(CellId::new(0, 2)),
            Some(Zone {
                category: ZoneCategory::Residential,
                density: ZoneDensity::Low
            })
        );
        let results = app.world().resource::<Messages<ZoneCommandResult>>();
        let result = results.iter_current_update_messages().next().unwrap();
        assert_eq!(result.command_id.get(), 71);
        assert_eq!(
            result.result,
            Ok(ZoneCommandOutcome::Set {
                changed_cells: vec![CellId::new(0, 2)]
            })
        );
        assert_eq!(app.world().resource::<SimulationClock>().tick(), 0);
    }

    #[test]
    fn road_build_and_removal_reconcile_existing_zones() {
        let mut roads = RoadNetwork::default();
        let cell = CellId::new(0, 2);
        let mut state = ZoningState::default();
        state.zones.insert(
            cell,
            Zone {
                category: ZoneCategory::Commercial,
                density: ZoneDensity::High,
            },
        );

        build_road(
            &mut roads,
            10,
            WorldPos::new(-40_000, 0, 0),
            WorldPos::new(40_000, 0, 0),
        );
        assert!(reconcile_road_zoning_state(&roads, &mut state).is_empty());
        assert!(state.zones.contains_key(&cell));

        build_road(
            &mut roads,
            11,
            WorldPos::new(-40_000, 0, 16_000),
            WorldPos::new(40_000, 0, 16_000),
        );
        assert_eq!(reconcile_road_zoning_state(&roads, &mut state), vec![cell]);
        assert!(!state.zones.contains_key(&cell));

        let mut frontage_roads = RoadNetwork::default();
        let mut frontage_state = ZoningState::default();
        frontage_state.zones.insert(
            cell,
            Zone {
                category: ZoneCategory::Residential,
                density: ZoneDensity::Low,
            },
        );
        build_road(
            &mut frontage_roads,
            12,
            WorldPos::new(-40_000, 0, 0),
            WorldPos::new(40_000, 0, 0),
        );
        assert!(reconcile_road_zoning_state(&frontage_roads, &mut frontage_state).is_empty());
        let segment = frontage_roads.segments().next().unwrap().id();
        let plan = frontage_roads
            .plan(RoadCommand::RemoveSegment {
                id: RoadCommandId::new(13),
                segment_id: segment,
            })
            .unwrap();
        frontage_roads.apply(plan).unwrap();
        assert_eq!(
            reconcile_road_zoning_state(&frontage_roads, &mut frontage_state),
            vec![cell]
        );
        assert!(frontage_state.zones.is_empty());
    }

    #[test]
    fn incremental_sync_matches_independent_oracle_for_seeded_road_edits() {
        let mut roads = RoadNetwork::default();
        build_road(
            &mut roads,
            99,
            WorldPos::new(-200_000, 0, -120_000),
            WorldPos::new(200_000, 0, -120_000),
        );
        let mut state = ZoningState::default();
        for x in -8..=8 {
            for z in -16..=16 {
                let cell = CellId::new(x, z);
                if oracle_can_zone(cell, &roads) {
                    state.zones.insert(
                        cell,
                        Zone {
                            category: ZoneCategory::Residential,
                            density: ZoneDensity::Low,
                        },
                    );
                }
            }
        }
        reconcile_road_zoning_state(&roads, &mut state);

        let mut expected_zones = state.zones.keys().copied().collect::<BTreeSet<_>>();
        let mut lanes = [0_i64, 1, 2, 3, 4, 5];
        let mut seed = 0x5eed_u64;
        for index in (1..lanes.len()).rev() {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let swap_index = (seed % (index as u64 + 1)) as usize;
            lanes.swap(index, swap_index);
        }

        let mut created = Vec::new();
        for (index, lane) in lanes.into_iter().enumerate() {
            let z = (lane - 2) * 48_000;
            build_road(
                &mut roads,
                100 + index as u64,
                WorldPos::new(-200_000, 0, z),
                WorldPos::new(200_000, 0, z),
            );
            created.push(roads.segments().last().unwrap().id());
            reconcile_road_zoning_state(&roads, &mut state);
            expected_zones.retain(|cell| oracle_can_zone(*cell, &roads));
            assert_eq!(
                state.zones.keys().copied().collect::<BTreeSet<_>>(),
                expected_zones
            );
        }

        for segment_id in created.into_iter().step_by(2) {
            let plan = roads
                .plan(RoadCommand::RemoveSegment {
                    id: RoadCommandId::new(500 + segment_id.get()),
                    segment_id,
                })
                .expect("seeded road removal should plan");
            roads.apply(plan).expect("seeded road removal should apply");
            reconcile_road_zoning_state(&roads, &mut state);
            expected_zones.retain(|cell| oracle_can_zone(*cell, &roads));
            assert_eq!(
                state.zones.keys().copied().collect::<BTreeSet<_>>(),
                expected_zones
            );
        }
    }

    #[test]
    fn long_16_km_road_edit_reconciles_only_zoned_cells_in_its_bounds() {
        let mut roads = RoadNetwork::default();
        build_road(
            &mut roads,
            7,
            WorldPos::new(-8_000_000, 0, 0),
            WorldPos::new(8_000_000, 0, 0),
        );
        build_road(
            &mut roads,
            8,
            WorldPos::new(-8_000_000, 0, 800_000),
            WorldPos::new(8_000_000, 0, 800_000),
        );

        let mut state = ZoningState::default();
        for x in -1_000..1_000 {
            for z in [2, 102] {
                state.zones.insert(
                    CellId::new(x, z),
                    Zone {
                        category: ZoneCategory::Residential,
                        density: ZoneDensity::Low,
                    },
                );
            }
        }
        assert!(reconcile_road_zoning_state(&roads, &mut state).is_empty());
        assert_eq!(state.zones.len(), 4_000);

        build_road(
            &mut roads,
            9,
            WorldPos::new(-8_000_000, 0, 16_000),
            WorldPos::new(8_000_000, 0, 16_000),
        );
        let mut candidates = BTreeSet::new();
        collect_zoned_candidates(
            &state.zones,
            WorldPos::new(-8_000_000, 0, 16_000),
            WorldPos::new(8_000_000, 0, 16_000),
            &mut candidates,
        );
        assert_eq!(candidates.len(), 2_000);
        assert!(candidates.iter().all(|cell| cell.z == 2));

        let removed = reconcile_road_zoning_state(&roads, &mut state);
        assert_eq!(removed.len(), 2_000);
        assert_eq!(state.zones.len(), 2_000);
        assert!(state.zones.keys().all(|cell| cell.z == 102));
        for cell in state.zones.keys().copied() {
            assert_eq!(can_zone(cell, &roads), oracle_can_zone(cell, &roads));
        }
    }
}
