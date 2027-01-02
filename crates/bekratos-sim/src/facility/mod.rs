//! Road-connected facility placement and strict M3 facility catalog.

use std::collections::{BTreeMap, BTreeSet};

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::change_detection::DetectChanges;
use bevy_ecs::message::{Message, MessageReader, MessageWriter, Messages};
use bevy_ecs::prelude::{Res, ResMut, Resource};
use bevy_ecs::schedule::IntoScheduleConfigs;
use serde::{Deserialize, Serialize};

use crate::{
    road::{RoadNetwork, SegmentId, WorldPos},
    schedule::SimulationSet,
    zoning::{CellChanged, CellId, ZoningState, can_zone, zoneable_subset},
};

const CATALOG_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FacilityKind {
    Electricity,
    Water,
    Sewage,
    Waste,
    Police,
    Fire,
    Health,
    Education,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FacilityDefinition {
    pub id: String,
    pub kind: FacilityKind,
    pub capacity: u64,
    pub range_mm: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UtilityDemand {
    pub category: crate::zoning::ZoneCategory,
    pub density: crate::zoning::ZoneDensity,
    pub level: u32,
    pub electricity: u64,
    pub water: u64,
    pub sewage: u64,
    pub waste: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogDocument {
    version: u32,
    facilities: Vec<FacilityDefinition>,
    demands: Vec<UtilityDemand>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FacilityCatalogError {
    Parse(String),
    UnsupportedVersion(u32),
    EmptyFacilities,
    EmptyDemands,
    DuplicateFacilityId(String),
    ZeroCapacity(String),
    InvalidRange(String),
    DuplicateDemand {
        category: crate::zoning::ZoneCategory,
        density: crate::zoning::ZoneDensity,
        level: u32,
    },
    ZeroLevel,
    MissingDemand {
        category: crate::zoning::ZoneCategory,
        density: crate::zoning::ZoneDensity,
        level: u32,
    },
}

impl std::fmt::Display for FacilityCatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(message) => write!(f, "RON parse error: {message}"),
            Self::UnsupportedVersion(version) => {
                write!(f, "unsupported facilities catalog version {version}")
            }
            Self::EmptyFacilities => f.write_str("facilities catalog contains no facilities"),
            Self::EmptyDemands => f.write_str("facilities catalog contains no demand rows"),
            Self::DuplicateFacilityId(id) => write!(f, "duplicate facility id '{id}'"),
            Self::ZeroCapacity(id) => write!(f, "facility '{id}' has zero capacity"),
            Self::InvalidRange(id) => {
                write!(f, "service facility '{id}' must have positive range_mm")
            }
            Self::DuplicateDemand {
                category,
                density,
                level,
            } => {
                write!(
                    f,
                    "duplicate demand row for {category:?}/{density:?}/level {level}"
                )
            }
            Self::ZeroLevel => f.write_str("demand level must be at least 1"),
            Self::MissingDemand {
                category,
                density,
                level,
            } => {
                write!(
                    f,
                    "missing demand row for {category:?}/{density:?}/level {level}"
                )
            }
        }
    }
}

impl std::error::Error for FacilityCatalogError {}

#[derive(Resource, Debug, Clone)]
pub struct FacilityCatalog {
    facilities: BTreeMap<String, FacilityDefinition>,
    demands:
        BTreeMap<(crate::zoning::ZoneCategory, crate::zoning::ZoneDensity, u32), UtilityDemand>,
}

impl FacilityCatalog {
    pub fn facilities(&self) -> &BTreeMap<String, FacilityDefinition> {
        &self.facilities
    }

    pub fn definition(&self, id: &str) -> Option<&FacilityDefinition> {
        self.facilities.get(id)
    }

    pub fn demand(
        &self,
        category: crate::zoning::ZoneCategory,
        density: crate::zoning::ZoneDensity,
        level: u32,
    ) -> Option<&UtilityDemand> {
        self.demands.get(&(category, density, level))
    }

    pub fn validate_for_buildings(
        &self,
        buildings: &crate::building::BuildingCatalog,
    ) -> Result<(), FacilityCatalogError> {
        for definition in buildings.entries() {
            let key = (definition.category, definition.density, definition.level);
            if !self.demands.contains_key(&key) {
                return Err(FacilityCatalogError::MissingDemand {
                    category: definition.category,
                    density: definition.density,
                    level: definition.level,
                });
            }
        }
        Ok(())
    }
}

pub fn parse_facility_catalog(source: &str) -> Result<FacilityCatalog, FacilityCatalogError> {
    let document: CatalogDocument =
        ron::from_str(source).map_err(|error| FacilityCatalogError::Parse(error.to_string()))?;
    if document.version != CATALOG_VERSION {
        return Err(FacilityCatalogError::UnsupportedVersion(document.version));
    }
    if document.facilities.is_empty() {
        return Err(FacilityCatalogError::EmptyFacilities);
    }
    if document.demands.is_empty() {
        return Err(FacilityCatalogError::EmptyDemands);
    }

    let mut facilities = BTreeMap::new();
    for definition in document.facilities {
        if definition.capacity == 0 {
            return Err(FacilityCatalogError::ZeroCapacity(definition.id));
        }
        let is_service = matches!(
            definition.kind,
            FacilityKind::Police
                | FacilityKind::Fire
                | FacilityKind::Health
                | FacilityKind::Education
        );
        if is_service && !definition.range_mm.is_some_and(|range| range > 0) {
            return Err(FacilityCatalogError::InvalidRange(definition.id));
        }
        let id = definition.id.clone();
        if facilities.insert(id.clone(), definition).is_some() {
            return Err(FacilityCatalogError::DuplicateFacilityId(id));
        }
    }

    let mut demands = BTreeMap::new();
    for demand in document.demands {
        if demand.level == 0 {
            return Err(FacilityCatalogError::ZeroLevel);
        }
        let key = (demand.category, demand.density, demand.level);
        if demands.insert(key, demand.clone()).is_some() {
            return Err(FacilityCatalogError::DuplicateDemand {
                category: demand.category,
                density: demand.density,
                level: demand.level,
            });
        }
    }
    Ok(FacilityCatalog {
        facilities,
        demands,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facility {
    definition_id: String,
}

impl Facility {
    pub fn definition_id(&self) -> &str {
        &self.definition_id
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PersistedFacility {
    cell: CellId,
    definition_id: String,
}

#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct FacilityState {
    facilities: BTreeMap<CellId, Facility>,
}

impl FacilityState {
    pub(crate) fn persistence_snapshot(&self) -> Vec<PersistedFacility> {
        self.facilities
            .iter()
            .map(|(cell, facility)| PersistedFacility {
                cell: *cell,
                definition_id: facility.definition_id.clone(),
            })
            .collect()
    }

    pub(crate) fn from_persistence_snapshot(
        records: Vec<PersistedFacility>,
        roads: &RoadNetwork,
        zones: &ZoningState,
        buildings: &crate::building::BuildingState,
        catalog: &FacilityCatalog,
    ) -> Result<Self, String> {
        let mut state = Self::default();
        let mut cells = Vec::with_capacity(records.len());
        for record in &records {
            if !record.cell.is_within_world_bounds() {
                return Err(format!(
                    "facility cell ({}, {}) is outside world bounds",
                    record.cell.x, record.cell.z
                ));
            }
            if catalog.definition(&record.definition_id).is_none() {
                return Err(format!(
                    "unknown facility definition '{}'",
                    record.definition_id
                ));
            }
            if zones.zone(record.cell).is_some() || buildings.building(record.cell).is_some() {
                return Err(format!(
                    "facility cell ({}, {}) conflicts with a zone or building",
                    record.cell.x, record.cell.z
                ));
            }
            cells.push(record.cell);
        }
        let zoneable = zoneable_subset(&cells, roads);
        if zoneable.len() != records.len() {
            return Err(
                "one or more saved facilities violate M3 road-frontage or clearance rules"
                    .to_owned(),
            );
        }
        for record in records {
            if state
                .facilities
                .insert(
                    record.cell,
                    Facility {
                        definition_id: record.definition_id,
                    },
                )
                .is_some()
            {
                return Err(format!(
                    "duplicate facility cell ({}, {})",
                    record.cell.x, record.cell.z
                ));
            }
        }
        Ok(state)
    }

    pub fn facilities(&self) -> &BTreeMap<CellId, Facility> {
        &self.facilities
    }

    pub fn facility(&self, cell: CellId) -> Option<&Facility> {
        self.facilities.get(&cell)
    }

    pub fn contains(&self, cell: CellId) -> bool {
        self.facilities.contains_key(&cell)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FacilityCommandId(u64);

impl FacilityCommandId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub enum FacilityCommand {
    Place {
        id: FacilityCommandId,
        cell: CellId,
        definition_id: String,
    },
    Remove {
        id: FacilityCommandId,
        cell: CellId,
    },
}

impl FacilityCommand {
    pub const fn id(&self) -> FacilityCommandId {
        match self {
            Self::Place { id, .. } | Self::Remove { id, .. } => *id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacilityCommandError {
    UnknownDefinition,
    OutsideWorld,
    NotZoneable,
    CellIsZoned,
    Occupied,
    MissingFacility,
}

#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FacilityCommandResult {
    pub command_id: FacilityCommandId,
    pub result: Result<(), FacilityCommandError>,
}

pub(super) struct FacilityPlugin;

impl Plugin for FacilityPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FacilityState>()
            .init_resource::<Messages<FacilityCommand>>()
            .add_message::<FacilityCommandResult>()
            .add_systems(
                FixedUpdate,
                (
                    apply_facility_commands.after(crate::zoning::process_zone_commands),
                    update_facility_command_messages,
                )
                    .chain()
                    .in_set(SimulationSet::ApplyCommands),
            );
    }
}

pub(crate) fn update_facility_command_messages(mut messages: ResMut<Messages<FacilityCommand>>) {
    messages.update();
}

pub(crate) fn apply_facility_commands(
    mut commands: MessageReader<FacilityCommand>,
    mut results: MessageWriter<FacilityCommandResult>,
    catalog: Option<Res<FacilityCatalog>>,
    roads: Res<RoadNetwork>,
    zones: Res<ZoningState>,
    mut state: ResMut<FacilityState>,
    mut changed: MessageWriter<CellChanged>,
) {
    if roads.is_changed() {
        let cells = state.facilities.keys().copied().collect::<Vec<_>>();
        let zoneable = zoneable_subset(&cells, &roads);
        let invalid = cells
            .into_iter()
            .filter(|cell| !zoneable.contains(cell))
            .collect::<Vec<_>>();
        for cell in invalid {
            state.facilities.remove(&cell);
            changed.write(CellChanged(cell));
        }
    }

    for command in commands.read() {
        let result = match command {
            FacilityCommand::Place {
                cell,
                definition_id,
                ..
            } => {
                if catalog
                    .as_ref()
                    .and_then(|value| value.definition(definition_id))
                    .is_none()
                {
                    Err(FacilityCommandError::UnknownDefinition)
                } else if !cell.is_within_world_bounds() {
                    Err(FacilityCommandError::OutsideWorld)
                } else if !can_zone(*cell, &roads) {
                    Err(FacilityCommandError::NotZoneable)
                } else if zones.zone(*cell).is_some() {
                    Err(FacilityCommandError::CellIsZoned)
                } else if state.contains(*cell) {
                    Err(FacilityCommandError::Occupied)
                } else {
                    state.facilities.insert(
                        *cell,
                        Facility {
                            definition_id: definition_id.clone(),
                        },
                    );
                    changed.write(CellChanged(*cell));
                    Ok(())
                }
            }
            FacilityCommand::Remove { cell, .. } => {
                if state.facilities.remove(cell).is_some() {
                    changed.write(CellChanged(*cell));
                    Ok(())
                } else {
                    Err(FacilityCommandError::MissingFacility)
                }
            }
        };
        results.write(FacilityCommandResult {
            command_id: command.id(),
            result,
        });
    }
}

/// Road attachment for a cell or facility, measured from the segment's stored start node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoadAccess {
    pub segment_id: crate::road::SegmentId,
    pub start_node: crate::road::NodeId,
    pub end_node: crate::road::NodeId,
    pub length_mm: u64,
    pub offset_mm: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DistanceFraction {
    numerator: u128,
    denominator: u128,
}

impl DistanceFraction {
    fn cmp_exact(self, other: Self) -> std::cmp::Ordering {
        let left_whole = self.numerator / self.denominator;
        let right_whole = other.numerator / other.denominator;
        left_whole.cmp(&right_whole).then_with(|| {
            let left_remainder = self.numerator % self.denominator;
            let right_remainder = other.numerator % other.denominator;
            (left_remainder * other.denominator).cmp(&(right_remainder * self.denominator))
        })
    }
}

fn integer_sqrt(value: u64) -> u64 {
    if value < 2 {
        return value;
    }
    let mut low = 1_u64;
    let mut high = value;
    while low + 1 < high {
        let middle = low + (high - low) / 2;
        if middle <= value / middle {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

fn segment_distance_fraction(
    point: crate::road::WorldPos,
    start: crate::road::WorldPos,
    end: crate::road::WorldPos,
) -> Option<(DistanceFraction, u64, u64)> {
    let dx = i128::from(end.x) - i128::from(start.x);
    let dz = i128::from(end.z) - i128::from(start.z);
    let px = i128::from(point.x) - i128::from(start.x);
    let pz = i128::from(point.z) - i128::from(start.z);
    let length_squared = dx * dx + dz * dz;
    if length_squared == 0 {
        return None;
    }
    let length_squared_u64 = u64::try_from(length_squared).ok()?;
    let length = integer_sqrt(length_squared_u64);
    let dot = px * dx + pz * dz;
    let (distance, offset) = if dot <= 0 {
        let distance = px * px + pz * pz;
        (
            DistanceFraction {
                numerator: distance as u128,
                denominator: 1,
            },
            0,
        )
    } else if dot >= length_squared {
        let ex = i128::from(point.x) - i128::from(end.x);
        let ez = i128::from(point.z) - i128::from(end.z);
        let distance = ex * ex + ez * ez;
        (
            DistanceFraction {
                numerator: distance as u128,
                denominator: 1,
            },
            length,
        )
    } else {
        let cross = dx * pz - dz * px;
        let numerator = (cross * cross) as u128;
        let projected_squared = (dot * dot / length_squared) as u64;
        let offset = integer_sqrt(projected_squared).min(length);
        (
            DistanceFraction {
                numerator,
                denominator: length_squared as u128,
            },
            offset,
        )
    };
    Some((distance, offset, length))
}

/// Finds the nearest finite road segment within an inclusive radius. Exact rational distance
/// comparison is used for interior projections; ties are resolved by SegmentId.
#[derive(Debug, Clone, Default)]
pub(crate) struct RoadAccessIndex {
    by_cell_x: BTreeMap<i64, Vec<SegmentId>>,
    columns_by_segment: BTreeMap<SegmentId, Vec<i64>>,
}

fn segment_access_columns(start: WorldPos, end: WorldPos) -> Vec<i64> {
    const ACCESS_RADIUS_MM: i128 = 24_000;
    let cell_size = i128::from(crate::zoning::CELL_SIZE_MM);
    let half_cell = cell_size / 2;
    let min_x = ((i128::from(start.x.min(end.x)) - ACCESS_RADIUS_MM - half_cell)
        .div_euclid(cell_size))
    .clamp(-2_000, 1_999) as i64;
    let max_x = ((i128::from(start.x.max(end.x)) + ACCESS_RADIUS_MM - half_cell)
        .div_euclid(cell_size))
    .clamp(-2_000, 1_999) as i64;
    (min_x..=max_x).collect()
}

fn insert_segment_access_index(
    index: &mut RoadAccessIndex,
    segment_id: SegmentId,
    start: WorldPos,
    end: WorldPos,
) {
    let columns = segment_access_columns(start, end);
    for &cell_x in &columns {
        let segment_ids = index.by_cell_x.entry(cell_x).or_default();
        if let Err(position) = segment_ids.binary_search(&segment_id) {
            segment_ids.insert(position, segment_id);
        }
    }
    index.columns_by_segment.insert(segment_id, columns);
}

/// Rebuilds the index only for the initial snapshot; later revisions replace only changed segments.
pub(crate) fn update_road_access_index(
    index: &mut RoadAccessIndex,
    roads: &RoadNetwork,
    changed_segments: &[SegmentId],
    rebuild_all: bool,
) {
    if rebuild_all {
        *index = RoadAccessIndex::default();
        for segment in roads.segments() {
            let start = roads
                .node(segment.start_node())
                .expect("segment start node exists")
                .position();
            let end = roads
                .node(segment.end_node())
                .expect("segment end node exists")
                .position();
            insert_segment_access_index(index, segment.id(), start, end);
        }
        return;
    }

    for segment_id in changed_segments {
        if let Some(columns) = index.columns_by_segment.remove(segment_id) {
            for cell_x in columns {
                let remove_column = if let Some(segment_ids) = index.by_cell_x.get_mut(&cell_x) {
                    if let Ok(position) = segment_ids.binary_search(segment_id) {
                        segment_ids.remove(position);
                    }
                    segment_ids.is_empty()
                } else {
                    false
                };
                if remove_column {
                    index.by_cell_x.remove(&cell_x);
                }
            }
        }

        if let Some(segment) = roads.segment(*segment_id) {
            let start = roads
                .node(segment.start_node())
                .expect("segment start node exists")
                .position();
            let end = roads
                .node(segment.end_node())
                .expect("segment end node exists")
                .position();
            insert_segment_access_index(index, *segment_id, start, end);
        }
    }
}

/// Builds an index from cell columns to candidate finite road segments expanded by 24 m.
pub(crate) fn build_road_access_index(roads: &RoadNetwork) -> RoadAccessIndex {
    let mut index = RoadAccessIndex::default();
    for segment in roads.segments() {
        let start = roads
            .node(segment.start_node())
            .expect("segment start node exists")
            .position();
        let end = roads
            .node(segment.end_node())
            .expect("segment end node exists")
            .position();
        insert_segment_access_index(&mut index, segment.id(), start, end);
    }
    index
}

fn road_access_from_segments(
    cell: CellId,
    roads: &RoadNetwork,
    segment_ids: impl Iterator<Item = SegmentId>,
) -> Option<RoadAccess> {
    const ACCESS_RADIUS_MM: u64 = 24_000;
    let point = crate::road::WorldPos::new(
        cell.x
            .checked_mul(crate::zoning::CELL_SIZE_MM)?
            .checked_add(crate::zoning::CELL_SIZE_MM / 2)?,
        0,
        cell.z
            .checked_mul(crate::zoning::CELL_SIZE_MM)?
            .checked_add(crate::zoning::CELL_SIZE_MM / 2)?,
    );
    let radius_squared = u128::from(ACCESS_RADIUS_MM) * u128::from(ACCESS_RADIUS_MM);
    let mut nearest: Option<(DistanceFraction, RoadAccess)> = None;
    for segment_id in segment_ids {
        let segment = roads.segment(segment_id)?;
        let start = roads.node(segment.start_node())?.position();
        let end = roads.node(segment.end_node())?.position();
        if i128::from(point.z) < i128::from(start.z.min(end.z)) - i128::from(ACCESS_RADIUS_MM)
            || i128::from(point.z) > i128::from(start.z.max(end.z)) + i128::from(ACCESS_RADIUS_MM)
        {
            continue;
        }
        let Some((distance, offset_mm, length_mm)) = segment_distance_fraction(point, start, end)
        else {
            continue;
        };
        if distance.numerator > radius_squared * distance.denominator {
            continue;
        }
        let access = RoadAccess {
            segment_id: segment.id(),
            start_node: segment.start_node(),
            end_node: segment.end_node(),
            length_mm,
            offset_mm,
        };
        let replace = nearest.as_ref().is_none_or(|(best_distance, best_access)| {
            distance
                .cmp_exact(*best_distance)
                .then_with(|| access.segment_id.cmp(&best_access.segment_id))
                == std::cmp::Ordering::Less
        });
        if replace {
            nearest = Some((distance, access));
        }
    }
    nearest.map(|(_, access)| access)
}

pub fn road_access(cell: CellId, roads: &RoadNetwork) -> Option<RoadAccess> {
    road_access_from_segments(cell, roads, roads.segments().map(|segment| segment.id()))
}

pub(crate) fn road_access_with_index(
    cell: CellId,
    roads: &RoadNetwork,
    index: &RoadAccessIndex,
) -> Option<RoadAccess> {
    road_access_from_segments(
        cell,
        roads,
        index.by_cell_x.get(&cell.x).into_iter().flatten().copied(),
    )
}

pub(crate) type RoadAdjacency = BTreeMap<crate::road::NodeId, Vec<(crate::road::NodeId, u64)>>;
pub(crate) type RoadSegmentSnapshot =
    BTreeMap<SegmentId, (crate::road::NodeId, crate::road::NodeId, WorldPos, WorldPos)>;

pub(crate) fn road_adjacency(roads: &RoadNetwork) -> RoadAdjacency {
    let mut adjacency = roads
        .nodes()
        .map(|node| (node.id(), Vec::new()))
        .collect::<BTreeMap<_, _>>();
    for segment in roads.segments() {
        let start = roads
            .node(segment.start_node())
            .expect("segment start node exists")
            .position();
        let end = roads
            .node(segment.end_node())
            .expect("segment end node exists")
            .position();
        let length = road_segment_length(start, end);
        adjacency
            .entry(segment.start_node())
            .or_default()
            .push((segment.end_node(), length));
        adjacency
            .entry(segment.end_node())
            .or_default()
            .push((segment.start_node(), length));
    }
    for edges in adjacency.values_mut() {
        edges.sort_unstable();
    }
    adjacency
}

fn road_segment_length(start: WorldPos, end: WorldPos) -> u64 {
    let dx = i128::from(end.x) - i128::from(start.x);
    let dz = i128::from(end.z) - i128::from(start.z);
    let squared_length =
        u64::try_from(dx * dx + dz * dz).expect("road segment squared length fits u64");
    integer_sqrt(squared_length)
}

/// Updates only the edges belonging to changed SegmentIds. Unchanged road adjacency is retained.
pub(crate) fn update_road_adjacency(
    adjacency: &mut RoadAdjacency,
    roads: &RoadNetwork,
    previous: &RoadSegmentSnapshot,
    changed_segments: &[SegmentId],
    rebuild_all: bool,
) {
    if rebuild_all {
        *adjacency = road_adjacency(roads);
        return;
    }

    let mut touched_nodes = BTreeSet::new();
    for segment_id in changed_segments {
        if let Some((start_node, end_node, start, end)) = previous.get(segment_id) {
            let length = road_segment_length(*start, *end);
            if let Some(edges) = adjacency.get_mut(start_node)
                && let Ok(position) = edges.binary_search(&(*end_node, length))
            {
                edges.remove(position);
            }
            if let Some(edges) = adjacency.get_mut(end_node)
                && let Ok(position) = edges.binary_search(&(*start_node, length))
            {
                edges.remove(position);
            }
            touched_nodes.insert(*start_node);
            touched_nodes.insert(*end_node);
        }

        if let Some(segment) = roads.segment(*segment_id) {
            let start_node = segment.start_node();
            let end_node = segment.end_node();
            let start = roads
                .node(start_node)
                .expect("segment start node exists")
                .position();
            let end = roads
                .node(end_node)
                .expect("segment end node exists")
                .position();
            let length = road_segment_length(start, end);
            for (from, to) in [(start_node, end_node), (end_node, start_node)] {
                let edges = adjacency.entry(from).or_default();
                if let Err(position) = edges.binary_search(&(to, length)) {
                    edges.insert(position, (to, length));
                }
                touched_nodes.insert(from);
            }
        }
    }

    for node in touched_nodes {
        if roads.node(node).is_none() {
            adjacency.remove(&node);
        } else if let Some(edges) = adjacency.get_mut(&node) {
            edges.retain(|(neighbor, _)| roads.node(*neighbor).is_some());
        }
    }
}

/// Deterministic Dijkstra. The ordered frontier is keyed by (distance, NodeId).
/// Nodes beyond the maximum distance are not expanded or included in the returned map.
pub(crate) fn shortest_node_distances_from_adjacency(
    adjacency: &RoadAdjacency,
    source: crate::road::NodeId,
    max_distance: u64,
) -> BTreeMap<crate::road::NodeId, u64> {
    let mut distances = BTreeMap::from([(source, 0_u64)]);
    let mut frontier = BTreeSet::from([(0_u64, source)]);
    while let Some((distance, node)) = frontier.pop_first() {
        if distances.get(&node).copied() != Some(distance) {
            continue;
        }
        for &(next, weight) in adjacency.get(&node).into_iter().flatten() {
            let candidate = distance.saturating_add(weight);
            if candidate > max_distance {
                continue;
            }
            if distances.get(&next).is_none_or(|known| candidate < *known) {
                if let Some(previous) = distances.insert(next, candidate) {
                    frontier.remove(&(previous, next));
                }
                frontier.insert((candidate, next));
            }
        }
    }
    distances
}

pub fn shortest_node_distances(
    roads: &RoadNetwork,
    source: crate::road::NodeId,
) -> BTreeMap<crate::road::NodeId, u64> {
    let adjacency = road_adjacency(roads);
    shortest_node_distances_from_adjacency(&adjacency, source, u64::MAX)
}

/// Reusable shortest-path maps from both endpoints of one facility access segment.
#[derive(Debug, Clone)]
pub struct RoadDistanceMap {
    source: RoadAccess,
    max_distance: u64,
    from_start: BTreeMap<crate::road::NodeId, u64>,
    from_end: BTreeMap<crate::road::NodeId, u64>,
}

impl RoadDistanceMap {
    /// Shortest road distance to another access point, including direct travel on a shared segment.
    pub fn distance_to(&self, target: RoadAccess) -> Option<u64> {
        let mut best = (self.source.segment_id == target.segment_id)
            .then(|| self.source.offset_mm.abs_diff(target.offset_mm));
        for (distances, source_offset) in [
            (&self.from_start, self.source.offset_mm),
            (
                &self.from_end,
                self.source.length_mm.saturating_sub(self.source.offset_mm),
            ),
        ] {
            for (node, target_offset) in [
                (target.start_node, target.offset_mm),
                (
                    target.end_node,
                    target.length_mm.saturating_sub(target.offset_mm),
                ),
            ] {
                if let Some(path) = distances.get(&node) {
                    let total = source_offset
                        .saturating_add(*path)
                        .saturating_add(target_offset);
                    best = Some(best.map_or(total, |current: u64| current.min(total)));
                }
            }
        }
        best.filter(|distance| *distance <= self.max_distance)
    }
}

/// Precomputes Dijkstra maps once per source access point for reuse across many targets.
pub(crate) fn road_distances_from_access_with_adjacency(
    adjacency: &RoadAdjacency,
    source: RoadAccess,
    max_distance: u64,
) -> RoadDistanceMap {
    RoadDistanceMap {
        source,
        max_distance,
        from_start: shortest_node_distances_from_adjacency(
            adjacency,
            source.start_node,
            max_distance,
        ),
        from_end: shortest_node_distances_from_adjacency(adjacency, source.end_node, max_distance),
    }
}

pub fn road_distances_from_access(roads: &RoadNetwork, source: RoadAccess) -> RoadDistanceMap {
    let adjacency = road_adjacency(roads);
    road_distances_from_access_with_adjacency(&adjacency, source, u64::MAX)
}

/// Shortest route distance between two road attachments, including same-segment travel.
pub fn road_distance(roads: &RoadNetwork, first: RoadAccess, second: RoadAccess) -> Option<u64> {
    road_distances_from_access(roads, first).distance_to(second)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_dijkstra_matches_floyd_warshall(roads: &RoadNetwork) {
        let nodes = roads.nodes().map(|node| node.id()).collect::<Vec<_>>();
        let indices = nodes
            .iter()
            .enumerate()
            .map(|(index, node)| (*node, index))
            .collect::<BTreeMap<_, _>>();
        let count = nodes.len();
        let mut distances = vec![u64::MAX; count * count];
        for index in 0..count {
            distances[index * count + index] = 0;
        }
        for segment in roads.segments() {
            let start = roads.node(segment.start_node()).unwrap().position();
            let end = roads.node(segment.end_node()).unwrap().position();
            let dx = i128::from(end.x) - i128::from(start.x);
            let dz = i128::from(end.z) - i128::from(start.z);
            let squared_length =
                u64::try_from(dx * dx + dz * dz).expect("road segment squared length fits u64");
            let weight = integer_sqrt(squared_length);
            let a = indices[&segment.start_node()];
            let b = indices[&segment.end_node()];
            distances[a * count + b] = distances[a * count + b].min(weight);
            distances[b * count + a] = distances[b * count + a].min(weight);
        }

        for middle in 0..count {
            for start in 0..count {
                let first = distances[start * count + middle];
                if first == u64::MAX {
                    continue;
                }
                for end in 0..count {
                    let second = distances[middle * count + end];
                    if second == u64::MAX {
                        continue;
                    }
                    let candidate = first.saturating_add(second);
                    let index = start * count + end;
                    if candidate < distances[index] {
                        distances[index] = candidate;
                    }
                }
            }
        }

        for (source_index, source) in nodes.iter().copied().enumerate() {
            let actual = shortest_node_distances(roads, source);
            for (target_index, target) in nodes.iter().copied().enumerate() {
                let expected = distances[source_index * count + target_index];
                assert_eq!(
                    actual.get(&target).copied(),
                    (expected != u64::MAX).then_some(expected),
                    "shortest path mismatch from {:?} to {:?}",
                    source,
                    target
                );
            }
        }
    }

    #[test]
    fn reverse_direction_segments_keep_exact_floyd_warshall_distances() {
        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.world_mut()
            .write_message(crate::road::RoadCommand::BuildStraight {
                id: crate::road::RoadCommandId::new(1),
                start: crate::road::WorldPos::new(80_000, 0, 0),
                end: crate::road::WorldPos::new(0, 0, 0),
                road_type: crate::road::RoadTypeId::new(1),
            });
        app.world_mut().run_schedule(FixedUpdate);
        let roads = app.world().resource::<RoadNetwork>();
        assert_eq!(
            roads.segments().next().map(|segment| road_segment_length(
                roads.node(segment.start_node()).unwrap().position(),
                roads.node(segment.end_node()).unwrap().position(),
            )),
            Some(80_000)
        );
        assert_dijkstra_matches_floyd_warshall(roads);
    }

    #[test]
    fn seeded_build_remove_sequences_match_floyd_warshall_oracle() {
        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        let mut command_id = 1_u64;
        for x in [-40_000, 0, 40_000] {
            app.world_mut()
                .write_message(crate::road::RoadCommand::BuildStraight {
                    id: crate::road::RoadCommandId::new(command_id),
                    start: crate::road::WorldPos::new(x, 0, -40_000),
                    end: crate::road::WorldPos::new(x, 0, 40_000),
                    road_type: crate::road::RoadTypeId::new(1),
                });
            command_id += 1;
        }
        for z in [-40_000, 0, 40_000] {
            app.world_mut()
                .write_message(crate::road::RoadCommand::BuildStraight {
                    id: crate::road::RoadCommandId::new(command_id),
                    start: crate::road::WorldPos::new(-40_000, 0, z),
                    end: crate::road::WorldPos::new(40_000, 0, z),
                    road_type: crate::road::RoadTypeId::new(1),
                });
            command_id += 1;
        }
        app.world_mut().run_schedule(FixedUpdate);
        assert_dijkstra_matches_floyd_warshall(app.world().resource::<RoadNetwork>());

        let mut seed = 0x5eed_f10d_u64;
        for step in 0..20_u64 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            if step % 2 == 0 {
                let z = 120_000 + step as i64 * 16_000;
                app.world_mut()
                    .write_message(crate::road::RoadCommand::BuildStraight {
                        id: crate::road::RoadCommandId::new(command_id),
                        start: crate::road::WorldPos::new(-40_000, 0, z),
                        end: crate::road::WorldPos::new(40_000, 0, z),
                        road_type: crate::road::RoadTypeId::new(1),
                    });
                command_id += 1;
            } else {
                let segments = app
                    .world()
                    .resource::<RoadNetwork>()
                    .segments()
                    .map(|segment| segment.id())
                    .collect::<Vec<_>>();
                if !segments.is_empty() {
                    let index = (seed % segments.len() as u64) as usize;
                    app.world_mut()
                        .write_message(crate::road::RoadCommand::RemoveSegment {
                            id: crate::road::RoadCommandId::new(command_id),
                            segment_id: segments[index],
                        });
                    command_id += 1;
                }
            }
            app.world_mut().run_schedule(FixedUpdate);
            assert_dijkstra_matches_floyd_warshall(app.world().resource::<RoadNetwork>());
        }
    }

    fn test_road_chain() -> (RoadNetwork, RoadAdjacency) {
        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        for index in 0..4_u64 {
            let start = index as i64 * 10_000;
            let end = start + 10_000;
            app.world_mut()
                .write_message(crate::road::RoadCommand::BuildStraight {
                    id: crate::road::RoadCommandId::new(index + 1),
                    start: crate::road::WorldPos::new(start, 0, 0),
                    end: crate::road::WorldPos::new(end, 0, 0),
                    road_type: crate::road::RoadTypeId::new(1),
                });
        }
        app.world_mut().run_schedule(FixedUpdate);
        let roads = app.world().resource::<RoadNetwork>().clone();
        let adjacency = road_adjacency(&roads);
        (roads, adjacency)
    }

    fn snapshot_for_adjacency(roads: &RoadNetwork) -> RoadSegmentSnapshot {
        roads
            .segments()
            .map(|segment| {
                let start = roads.node(segment.start_node()).unwrap().position();
                let end = roads.node(segment.end_node()).unwrap().position();
                (
                    segment.id(),
                    (segment.start_node(), segment.end_node(), start, end),
                )
            })
            .collect()
    }

    fn changed_segments_for_test(
        previous: &RoadSegmentSnapshot,
        current: &RoadSegmentSnapshot,
    ) -> Vec<SegmentId> {
        let mut ids = previous
            .keys()
            .chain(current.keys())
            .copied()
            .collect::<BTreeSet<_>>();
        ids.retain(|id| previous.get(id) != current.get(id));
        ids.into_iter().collect()
    }

    #[test]
    fn incremental_road_adjacency_matches_full_rebuild_after_connect_and_cut() {
        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        for (id, start, end) in [
            (1, (0, 0), (80_000, 0)),
            (2, (200_000, 0), (280_000, 0)),
            (3, (400_000, 0), (480_000, 0)),
        ] {
            app.world_mut()
                .write_message(crate::road::RoadCommand::BuildStraight {
                    id: crate::road::RoadCommandId::new(id),
                    start: crate::road::WorldPos::new(start.0, 0, start.1),
                    end: crate::road::WorldPos::new(end.0, 0, end.1),
                    road_type: crate::road::RoadTypeId::new(1),
                });
        }
        app.world_mut().run_schedule(FixedUpdate);

        let roads_before = app.world().resource::<RoadNetwork>().clone();
        let snapshot_before = snapshot_for_adjacency(&roads_before);
        let mut incremental = road_adjacency(&roads_before);
        assert_eq!(incremental, road_adjacency(&roads_before));

        app.world_mut()
            .write_message(crate::road::RoadCommand::BuildStraight {
                id: crate::road::RoadCommandId::new(4),
                start: crate::road::WorldPos::new(80_000, 0, 0),
                end: crate::road::WorldPos::new(200_000, 0, 0),
                road_type: crate::road::RoadTypeId::new(1),
            });
        app.world_mut().run_schedule(FixedUpdate);

        let roads_connected = app.world().resource::<RoadNetwork>().clone();
        let snapshot_connected = snapshot_for_adjacency(&roads_connected);
        let changed = changed_segments_for_test(&snapshot_before, &snapshot_connected);
        update_road_adjacency(
            &mut incremental,
            &roads_connected,
            &snapshot_before,
            &changed,
            false,
        );
        assert_eq!(incremental, road_adjacency(&roads_connected));

        let connector = roads_connected
            .segments()
            .find(|segment| {
                let start = roads_connected
                    .node(segment.start_node())
                    .unwrap()
                    .position();
                let end = roads_connected.node(segment.end_node()).unwrap().position();
                start.x.min(end.x) == 80_000 && start.x.max(end.x) == 200_000
            })
            .expect("connector segment exists")
            .id();
        app.world_mut()
            .write_message(crate::road::RoadCommand::RemoveSegment {
                id: crate::road::RoadCommandId::new(5),
                segment_id: connector,
            });
        app.world_mut().run_schedule(FixedUpdate);

        let roads_cut = app.world().resource::<RoadNetwork>().clone();
        let snapshot_cut = snapshot_for_adjacency(&roads_cut);
        let changed = changed_segments_for_test(&snapshot_connected, &snapshot_cut);
        update_road_adjacency(
            &mut incremental,
            &roads_cut,
            &snapshot_connected,
            &changed,
            false,
        );
        assert_eq!(incremental, road_adjacency(&roads_cut));
    }

    #[test]
    fn indexed_road_access_matches_full_segment_scan() {
        let (roads, _) = test_road_chain();
        let index = build_road_access_index(&roads);
        for x in -12..=24 {
            for z in -8..=8 {
                let cell = crate::zoning::CellId::new(x, z);
                assert_eq!(
                    road_access_with_index(cell, &roads, &index),
                    road_access(cell, &roads),
                    "indexed access mismatch for cell {cell:?}"
                );
            }
        }
    }

    #[test]
    fn bounded_dijkstra_stops_expanding_at_the_inclusive_limit() {
        let (roads, adjacency) = test_road_chain();
        let nodes = roads.nodes().map(|node| node.id()).collect::<Vec<_>>();
        let distances = shortest_node_distances_from_adjacency(&adjacency, nodes[0], 20_000);
        assert_eq!(distances.get(&nodes[0]), Some(&0));
        assert_eq!(distances.get(&nodes[1]), Some(&10_000));
        assert_eq!(distances.get(&nodes[2]), Some(&20_000));
        assert!(!distances.contains_key(&nodes[3]));
        assert!(!distances.contains_key(&nodes[4]));
    }

    #[test]
    fn same_segment_service_distance_includes_exact_range_boundary() {
        let (roads, adjacency) = test_road_chain();
        let source_segment = roads.segments().next().unwrap();
        let target_segment = roads.segments().nth(1).unwrap();
        let source = RoadAccess {
            segment_id: source_segment.id(),
            start_node: source_segment.start_node(),
            end_node: source_segment.end_node(),
            length_mm: 10_000,
            offset_mm: 0,
        };
        let at_boundary = RoadAccess {
            segment_id: target_segment.id(),
            start_node: target_segment.start_node(),
            end_node: target_segment.end_node(),
            length_mm: 10_000,
            offset_mm: 0,
        };
        let map = road_distances_from_access_with_adjacency(&adjacency, source, 10_000);
        assert_eq!(map.distance_to(at_boundary), Some(10_000));
        let beyond_boundary = RoadAccess {
            offset_mm: 1_001,
            ..at_boundary
        };
        assert_eq!(map.distance_to(beyond_boundary), None);
    }

    #[test]
    fn integer_square_root_is_exact_at_square_boundaries() {
        for value in [
            0,
            1,
            2,
            3,
            4,
            8,
            9,
            15,
            16,
            17,
            1_000_000,
            2_048_000_000_000_000,
        ] {
            let root = integer_sqrt(value);
            assert!(root * root <= value);
            assert!(
                (root + 1)
                    .checked_mul(root + 1)
                    .is_none_or(|next| next > value)
            );
        }
    }

    #[test]
    fn rational_distance_comparison_is_exact() {
        let nearer = DistanceFraction {
            numerator: 1,
            denominator: 3,
        };
        let farther = DistanceFraction {
            numerator: 2,
            denominator: 5,
        };
        assert_eq!(nearer.cmp_exact(farther), std::cmp::Ordering::Less);
        assert_eq!(farther.cmp_exact(nearer), std::cmp::Ordering::Greater);
    }

    #[test]
    fn shipped_catalog_is_strict_and_covers_every_building_definition() {
        let facilities =
            parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
                .expect("shipped facility catalog parses");
        let buildings = crate::building::parse_catalog(include_str!(
            "../../../../assets/buildings/catalog.ron"
        ))
        .expect("shipped building catalog parses");
        facilities.validate_for_buildings(&buildings).unwrap();
        assert_eq!(facilities.facilities().len(), 8);
        assert_eq!(facilities.demands.len(), 12);
    }

    #[test]
    fn rejected_facility_command_reports_its_id_without_mutating_state() {
        use bevy_ecs::message::Messages;

        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.insert_resource(
            parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
                .unwrap(),
        );
        app.world_mut()
            .write_message(crate::road::RoadCommand::BuildStraight {
                id: crate::road::RoadCommandId::new(1),
                start: crate::road::WorldPos::new(0, 0, 0),
                end: crate::road::WorldPos::new(80_000, 0, 0),
                road_type: crate::road::RoadTypeId::new(1),
            });
        app.world_mut().run_schedule(FixedUpdate);
        let cell = crate::zoning::CellId::new(0, 1);
        let command_id = FacilityCommandId::new(44);
        app.world_mut().write_message(FacilityCommand::Place {
            id: command_id,
            cell,
            definition_id: "unknown_facility".to_owned(),
        });
        app.world_mut().run_schedule(FixedUpdate);

        let results = app.world().resource::<Messages<FacilityCommandResult>>();
        let result = results.iter_current_update_messages().next().unwrap();
        assert_eq!(result.command_id, command_id);
        assert_eq!(result.result, Err(FacilityCommandError::UnknownDefinition));
        assert!(
            app.world()
                .resource::<FacilityState>()
                .facilities()
                .is_empty()
        );
    }

    #[test]
    fn catalog_parser_rejects_unknown_fields_and_duplicate_ids() {
        let valid = r#"(
            version: 1,
            facilities: [
                (id: "power", kind: electricity, capacity: 100, range_mm: None),
                (id: "police", kind: police, capacity: 10, range_mm: Some(24000)),
            ],
            demands: [
                (category: residential, density: low, level: 1, electricity: 1, water: 1, sewage: 1, waste: 1),
            ],
        )"#;
        assert_eq!(parse_facility_catalog(valid).unwrap().facilities().len(), 2);
        assert!(matches!(
            parse_facility_catalog(&valid.replace("version: 1", "version: 1, unexpected: true")),
            Err(FacilityCatalogError::Parse(_))
        ));
        assert!(matches!(
            parse_facility_catalog(&valid.replace("id: \"police\"", "id: \"power\"")),
            Err(FacilityCatalogError::DuplicateFacilityId(_))
        ));
    }
}
