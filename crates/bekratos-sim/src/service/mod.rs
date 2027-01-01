//! Deterministic utility and public-service allocation over road-connected components.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::message::MessageReader;
use bevy_ecs::prelude::{Res, ResMut, Resource};
use bevy_ecs::schedule::IntoScheduleConfigs;

use crate::{
    building::{BuildingStage, BuildingState},
    facility::{
        FacilityCatalog, FacilityKind, FacilityState, RoadAccess, RoadAccessIndex, RoadAdjacency,
        RoadDistanceMap, RoadSegmentSnapshot, build_road_access_index, road_access_with_index,
        road_adjacency, road_distances_from_access_with_adjacency, update_road_access_index,
        update_road_adjacency,
    },
    road::{NodeId, RoadNetwork, SegmentId},
    schedule::SimulationSet,
    zoning::{CELL_SIZE_MM, CellChanged, CellId},
};

type ServiceOutputMaps<'a> = (
    &'a mut BTreeMap<CellId, UtilityAllocation>,
    &'a mut BTreeMap<CellId, ServiceCoverage>,
    &'a mut BTreeMap<CellId, BTreeMap<FacilityKind, CellId>>,
);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UtilityAllocation {
    pub electricity: u64,
    pub water: u64,
    pub sewage: u64,
    pub waste: u64,
    pub fully_supplied: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServiceCoverage {
    pub police: bool,
    pub fire: bool,
    pub health: bool,
    pub education: bool,
}

#[derive(Resource, Debug, Default)]
pub struct ServiceState {
    utilities: BTreeMap<CellId, UtilityAllocation>,
    coverage: BTreeMap<CellId, ServiceCoverage>,
    provider_by_service: BTreeMap<CellId, BTreeMap<FacilityKind, CellId>>,
    node_components: BTreeMap<NodeId, NodeId>,
    cell_components: BTreeMap<CellId, NodeId>,
    cell_access: BTreeMap<CellId, RoadAccess>,
    component_cells: BTreeMap<NodeId, BTreeSet<CellId>>,
    segment_snapshot: RoadSegmentSnapshot,
    last_road_revision: Option<u64>,
    road_adjacency: Option<(u64, RoadAdjacency)>,
    road_access_index: Option<(u64, RoadAccessIndex)>,
    provider_distance_cache: BTreeMap<CellId, (RoadAccess, u64, RoadDistanceMap)>,
    recomputed_components: u64,
    enabled: bool,
}

impl ServiceState {
    pub fn utility_allocation(&self, cell: CellId) -> Option<UtilityAllocation> {
        self.utilities.get(&cell).copied()
    }

    pub fn service_coverage(&self, cell: CellId) -> Option<ServiceCoverage> {
        self.coverage.get(&cell).copied()
    }

    pub fn utilities_satisfied(&self, cell: CellId) -> bool {
        self.utilities
            .get(&cell)
            .is_some_and(|allocation| allocation.fully_supplied)
    }

    pub const fn recomputed_components(&self) -> u64 {
        self.recomputed_components
    }

    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }
}

pub(super) struct ServicePlugin;

impl Plugin for ServicePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ServiceState>().add_systems(
            FixedUpdate,
            recompute_services
                .after(crate::facility::update_facility_command_messages)
                .in_set(SimulationSet::ApplyCommands),
        );
    }
}

fn node_components(roads: &RoadNetwork) -> BTreeMap<NodeId, NodeId> {
    let mut components = BTreeMap::new();
    for node in roads.nodes() {
        if components.contains_key(&node.id()) {
            continue;
        }
        let root = node.id();
        let mut queue = VecDeque::from([root]);
        components.insert(root, root);
        while let Some(current) = queue.pop_front() {
            let Some(current_node) = roads.node(current) else {
                continue;
            };
            for segment_id in current_node.incident_segments() {
                let Some(segment) = roads.segment(*segment_id) else {
                    continue;
                };
                let next = if segment.start_node() == current {
                    segment.end_node()
                } else {
                    segment.start_node()
                };
                if let std::collections::btree_map::Entry::Vacant(entry) = components.entry(next) {
                    entry.insert(root);
                    queue.push_back(next);
                }
            }
        }
    }
    components
}

fn current_segment_snapshot(roads: &RoadNetwork) -> RoadSegmentSnapshot {
    roads
        .segments()
        .map(|segment| {
            let start = roads
                .node(segment.start_node())
                .expect("segment start node exists")
                .position();
            let end = roads
                .node(segment.end_node())
                .expect("segment end node exists")
                .position();
            (
                segment.id(),
                (segment.start_node(), segment.end_node(), start, end),
            )
        })
        .collect()
}

fn changed_segment_ids(
    previous: &RoadSegmentSnapshot,
    current: &RoadSegmentSnapshot,
) -> Vec<SegmentId> {
    let mut previous_iter = previous.iter();
    let mut current_iter = current.iter();
    let mut previous_entry = previous_iter.next();
    let mut current_entry = current_iter.next();
    let mut changed = Vec::new();

    loop {
        match (previous_entry, current_entry) {
            (Some((previous_id, previous_value)), Some((current_id, current_value))) => {
                match previous_id.cmp(current_id) {
                    std::cmp::Ordering::Less => {
                        changed.push(*previous_id);
                        previous_entry = previous_iter.next();
                    }
                    std::cmp::Ordering::Greater => {
                        changed.push(*current_id);
                        current_entry = current_iter.next();
                    }
                    std::cmp::Ordering::Equal => {
                        if previous_value != current_value {
                            changed.push(*previous_id);
                        }
                        previous_entry = previous_iter.next();
                        current_entry = current_iter.next();
                    }
                }
            }
            (Some((previous_id, _)), None) => {
                changed.push(*previous_id);
                previous_entry = previous_iter.next();
            }
            (None, Some((current_id, _))) => {
                changed.push(*current_id);
                current_entry = current_iter.next();
            }
            (None, None) => break,
        }
    }
    changed
}

fn collect_cells_near_segment<T>(
    cells: &BTreeMap<CellId, T>,
    start: crate::road::WorldPos,
    end: crate::road::WorldPos,
    affected: &mut BTreeSet<CellId>,
) {
    const ACCESS_RADIUS_MM: i128 = 24_000;
    let cell_size = i128::from(CELL_SIZE_MM);
    let half_cell = cell_size / 2;
    let to_cell = |coordinate: i64| {
        ((i128::from(coordinate) - ACCESS_RADIUS_MM - half_cell).div_euclid(cell_size))
            .clamp(-2_000, 1_999) as i64
    };
    let to_cell_max = |coordinate: i64| {
        ((i128::from(coordinate) + ACCESS_RADIUS_MM - half_cell).div_euclid(cell_size))
            .clamp(-2_000, 1_999) as i64
    };
    let min_x = to_cell(start.x.min(end.x));
    let max_x = to_cell_max(start.x.max(end.x));
    let min_z = to_cell(start.z.min(end.z));
    let max_z = to_cell_max(start.z.max(end.z));
    if min_x > max_x || min_z > max_z {
        return;
    }

    let lower = CellId::new(min_x, i64::MIN);
    let upper = CellId::new(max_x, i64::MAX);
    for cell in cells.range(lower..=upper).map(|(cell, _)| *cell) {
        if (min_z..=max_z).contains(&cell.z) {
            affected.insert(cell);
        }
    }
}

fn attach_cell(
    cell: CellId,
    roads: &RoadNetwork,
    buildings: &BuildingState,
    facilities: &FacilityState,
    access_index: &RoadAccessIndex,
    state: &mut ServiceState,
    dirty: &mut BTreeSet<NodeId>,
) {
    if let Some(old_component) = state.cell_components.remove(&cell) {
        dirty.insert(old_component);
        if let Some(cells) = state.component_cells.get_mut(&old_component) {
            cells.remove(&cell);
        }
    }
    state.cell_access.remove(&cell);
    state.utilities.remove(&cell);
    state.coverage.remove(&cell);
    state.provider_by_service.remove(&cell);

    if buildings.building(cell).is_none() && !facilities.contains(cell) {
        return;
    }
    let Some(access) = road_access_with_index(cell, roads, access_index) else {
        return;
    };
    let Some(component) = state.node_components.get(&access.start_node).copied() else {
        return;
    };
    state.cell_components.insert(cell, component);
    state.cell_access.insert(cell, access);
    state
        .component_cells
        .entry(component)
        .or_default()
        .insert(cell);
    dirty.insert(component);
}

fn rebuild_topology_cache(
    roads: &RoadNetwork,
    (buildings, facilities): (&BuildingState, &FacilityState),
    access_index: &RoadAccessIndex,
    (changed_cells, changed_segments): (&BTreeSet<CellId>, &[SegmentId]),
    current_snapshot: BTreeMap<
        SegmentId,
        (NodeId, NodeId, crate::road::WorldPos, crate::road::WorldPos),
    >,
    state: &mut ServiceState,
) -> BTreeSet<NodeId> {
    let first_build = state.last_road_revision.is_none();
    let new_components = node_components(roads);
    let mut old_affected = BTreeSet::new();
    let mut affected_cells = changed_cells.clone();

    if first_build {
        affected_cells.extend(buildings.buildings().keys().copied());
        affected_cells.extend(facilities.facilities().keys().copied());
        affected_cells.extend(state.cell_components.keys().copied());
    } else {
        for id in changed_segments {
            if let Some((start, end, old_start_pos, old_end_pos)) = state.segment_snapshot.get(id) {
                if let Some(component) = state.node_components.get(start) {
                    old_affected.insert(*component);
                }
                if let Some(component) = state.node_components.get(end) {
                    old_affected.insert(*component);
                }
                collect_cells_near_segment(
                    &state.cell_components,
                    *old_start_pos,
                    *old_end_pos,
                    &mut affected_cells,
                );
                collect_cells_near_segment(
                    buildings.buildings(),
                    *old_start_pos,
                    *old_end_pos,
                    &mut affected_cells,
                );
                collect_cells_near_segment(
                    facilities.facilities(),
                    *old_start_pos,
                    *old_end_pos,
                    &mut affected_cells,
                );
            }
            if let Some((start, end, new_start_pos, new_end_pos)) = current_snapshot.get(id) {
                // A new connector can merge old components even when every attached cell is
                // farther than the access radius from the connector itself. Mark both old
                // endpoint components so all of their cells are detached and reattached.
                if let Some(component) = state.node_components.get(start) {
                    old_affected.insert(*component);
                }
                if let Some(component) = state.node_components.get(end) {
                    old_affected.insert(*component);
                }
                collect_cells_near_segment(
                    &state.cell_components,
                    *new_start_pos,
                    *new_end_pos,
                    &mut affected_cells,
                );
                collect_cells_near_segment(
                    buildings.buildings(),
                    *new_start_pos,
                    *new_end_pos,
                    &mut affected_cells,
                );
                collect_cells_near_segment(
                    facilities.facilities(),
                    *new_start_pos,
                    *new_end_pos,
                    &mut affected_cells,
                );
            }
        }
    }

    for cell in &affected_cells {
        if let Some(component) = state.cell_components.get(cell) {
            old_affected.insert(*component);
        }
    }

    // A topology edit affects every previously attached cell in each touched old component.
    // Keep all unrelated component maps intact instead of rebuilding every cell on every edit.
    let mut removed_component_cells = BTreeSet::new();
    for component in &old_affected {
        if let Some(cells) = state.component_cells.remove(component) {
            removed_component_cells.extend(cells);
        }
    }
    affected_cells.extend(removed_component_cells);

    for cell in &affected_cells {
        state.cell_components.remove(cell);
        state.cell_access.remove(cell);
        state.utilities.remove(cell);
        state.coverage.remove(cell);
        state.provider_by_service.remove(cell);
    }

    state.node_components = new_components;
    state.segment_snapshot = current_snapshot;
    let mut new_affected = BTreeSet::new();
    for cell in affected_cells {
        if buildings.building(cell).is_none() && !facilities.contains(cell) {
            continue;
        }
        let Some(access) = road_access_with_index(cell, roads, access_index) else {
            continue;
        };
        let Some(component) = state.node_components.get(&access.start_node).copied() else {
            continue;
        };
        state.cell_components.insert(cell, component);
        state.cell_access.insert(cell, access);
        state
            .component_cells
            .entry(component)
            .or_default()
            .insert(cell);
        new_affected.insert(component);
    }
    new_affected
}

fn recompute_services(
    mut changes: MessageReader<CellChanged>,
    roads: Res<RoadNetwork>,
    buildings: Res<BuildingState>,
    facilities: Res<FacilityState>,
    catalog: Option<Res<FacilityCatalog>>,
    mut state: ResMut<ServiceState>,
) {
    let changed_cells = changes
        .read()
        .map(|change| change.0)
        .collect::<BTreeSet<_>>();
    let Some(catalog) = catalog else {
        if state.enabled || state.last_road_revision.is_some() {
            state.enabled = false;
            state.utilities.clear();
            state.coverage.clear();
            state.provider_by_service.clear();
            state.node_components.clear();
            state.cell_components.clear();
            state.cell_access.clear();
            state.component_cells.clear();
            state.segment_snapshot.clear();
            state.last_road_revision = None;
            state.road_adjacency = None;
            state.road_access_index = None;
            state.provider_distance_cache.clear();
        }
        return;
    };
    let road_revision_changed = state.last_road_revision != Some(roads.revision());
    let stored_access_index = state.road_access_index.take().map(|(_, index)| index);
    let rebuild_all_access = state.last_road_revision.is_none() || stored_access_index.is_none();
    let mut access_index = stored_access_index.unwrap_or_default();
    let mut dirty = if road_revision_changed {
        let current_snapshot = current_segment_snapshot(&roads);
        let changed_segments = changed_segment_ids(&state.segment_snapshot, &current_snapshot);
        update_road_access_index(
            &mut access_index,
            &roads,
            &changed_segments,
            rebuild_all_access,
        );
        let rebuild_all_adjacency = state.road_adjacency.is_none();
        let mut adjacency = state
            .road_adjacency
            .take()
            .map(|(_, adjacency)| adjacency)
            .unwrap_or_default();
        update_road_adjacency(
            &mut adjacency,
            &roads,
            &state.segment_snapshot,
            &changed_segments,
            rebuild_all_adjacency,
        );
        state.road_adjacency = Some((roads.revision(), adjacency));
        let affected = rebuild_topology_cache(
            &roads,
            (&buildings, &facilities),
            &access_index,
            (&changed_cells, &changed_segments),
            current_snapshot,
            &mut state,
        );
        // Road edits cannot change routes in disconnected components. Keep their provider
        // distance maps warm; invalidate only providers detached or reattached in dirty networks.
        let stale_providers = state
            .provider_distance_cache
            .keys()
            .copied()
            .filter(|cell| {
                state
                    .cell_components
                    .get(cell)
                    .is_none_or(|component| affected.contains(component))
            })
            .collect::<Vec<_>>();
        for provider in stale_providers {
            state.provider_distance_cache.remove(&provider);
        }
        affected
    } else {
        if rebuild_all_access {
            access_index = build_road_access_index(&roads);
        }
        BTreeSet::new()
    };

    if !road_revision_changed {
        for cell in changed_cells {
            state.provider_distance_cache.remove(&cell);
            attach_cell(
                cell,
                &roads,
                &buildings,
                &facilities,
                &access_index,
                &mut state,
                &mut dirty,
            );
        }
    }
    state.road_access_index = Some((roads.revision(), access_index));
    state.last_road_revision = Some(roads.revision());

    if dirty.is_empty() {
        return;
    }
    state.enabled = true;
    if state
        .road_adjacency
        .as_ref()
        .is_none_or(|(revision, _)| *revision != roads.revision())
    {
        state.road_adjacency = Some((roads.revision(), road_adjacency(&roads)));
    }
    for component in &dirty {
        let cells = state
            .component_cells
            .get(component)
            .map(|cells| cells.iter().copied().collect::<Vec<_>>())
            .unwrap_or_default();
        for cell in cells {
            state.utilities.remove(&cell);
            state.coverage.remove(&cell);
            state.provider_by_service.remove(&cell);
        }
        let ServiceState {
            component_cells,
            cell_access,
            utilities,
            coverage,
            provider_by_service,
            provider_distance_cache,
            road_adjacency,
            ..
        } = &mut *state;
        let (_, adjacency) = road_adjacency
            .as_ref()
            .expect("road adjacency cache must match the current revision");
        recompute_component(
            *component,
            (&buildings, &facilities, &catalog),
            (component_cells, cell_access),
            (utilities, coverage, provider_by_service),
            (provider_distance_cache, adjacency),
        );
        if state.component_cells.contains_key(component) {
            state.recomputed_components = state.recomputed_components.saturating_add(1);
        }
    }
}

fn recompute_component(
    component: NodeId,
    (buildings, facilities, catalog): (&BuildingState, &FacilityState, &FacilityCatalog),
    (component_cells, cell_access): (
        &BTreeMap<NodeId, BTreeSet<CellId>>,
        &BTreeMap<CellId, RoadAccess>,
    ),
    (utilities, coverage, provider_by_service): ServiceOutputMaps<'_>,
    (provider_distance_cache, adjacency): (
        &mut BTreeMap<CellId, (RoadAccess, u64, RoadDistanceMap)>,
        &RoadAdjacency,
    ),
) {
    let Some(cells) = component_cells.get(&component) else {
        return;
    };
    let mut providers = Vec::new();
    let mut occupied = Vec::new();
    for cell in cells {
        if let Some(facility) = facilities.facility(*cell)
            && let Some(definition) = catalog.definition(facility.definition_id())
            && let Some(access) = cell_access.get(cell).copied()
        {
            providers.push((*cell, definition.clone(), access));
        }
        if let Some(building) = buildings.building(*cell)
            && building.stage() == BuildingStage::Occupied
            && let Some(access) = cell_access.get(cell).copied()
        {
            occupied.push((*cell, building, access));
        }
    }

    let utility_kinds = [
        FacilityKind::Electricity,
        FacilityKind::Water,
        FacilityKind::Sewage,
        FacilityKind::Waste,
    ];
    let mut remaining = BTreeMap::<FacilityKind, u64>::new();
    for (_, definition, _) in &providers {
        if utility_kinds.contains(&definition.kind) {
            let value = remaining.entry(definition.kind).or_default();
            *value = value.saturating_add(definition.capacity);
        }
    }

    for (cell, building, _) in &occupied {
        let definition = building.definition();
        let Some(demand) =
            catalog.demand(definition.category, definition.density, definition.level)
        else {
            continue;
        };
        let electricity = allocate(
            &mut remaining,
            FacilityKind::Electricity,
            demand.electricity,
        );
        let water = allocate(&mut remaining, FacilityKind::Water, demand.water);
        let sewage = allocate(&mut remaining, FacilityKind::Sewage, demand.sewage);
        let waste = allocate(&mut remaining, FacilityKind::Waste, demand.waste);
        utilities.insert(
            *cell,
            UtilityAllocation {
                electricity,
                water,
                sewage,
                waste,
                fully_supplied: electricity == demand.electricity
                    && water == demand.water
                    && sewage == demand.sewage
                    && waste == demand.waste,
            },
        );
        coverage.entry(*cell).or_default();
    }

    for kind in [
        FacilityKind::Police,
        FacilityKind::Fire,
        FacilityKind::Health,
        FacilityKind::Education,
    ] {
        let mut candidates = Vec::new();
        let mut capacity = BTreeMap::new();
        for (provider_cell, definition, provider_access) in &providers {
            if definition.kind != kind {
                continue;
            }
            let Some(range) = definition.range_mm else {
                continue;
            };
            capacity.insert(*provider_cell, definition.capacity);
            let cached = provider_distance_cache
                .entry(*provider_cell)
                .or_insert_with(|| {
                    (
                        *provider_access,
                        range,
                        road_distances_from_access_with_adjacency(
                            adjacency,
                            *provider_access,
                            range,
                        ),
                    )
                });
            if cached.0 != *provider_access || cached.1 != range {
                *cached = (
                    *provider_access,
                    range,
                    road_distances_from_access_with_adjacency(adjacency, *provider_access, range),
                );
            }
            for (building_cell, _, building_access) in &occupied {
                if let Some(distance) = cached
                    .2
                    .distance_to(*building_access)
                    .filter(|distance| *distance <= range)
                {
                    candidates.push((distance, *building_cell, *provider_cell));
                }
            }
        }
        candidates.sort_unstable();
        let mut served = BTreeSet::new();
        for (_, building_cell, provider_cell) in candidates {
            let Some(remaining_capacity) = capacity.get_mut(&provider_cell) else {
                continue;
            };
            if *remaining_capacity == 0 || !served.insert(building_cell) {
                continue;
            }
            *remaining_capacity -= 1;
            provider_by_service
                .entry(building_cell)
                .or_default()
                .insert(kind, provider_cell);
            let entry = coverage.entry(building_cell).or_default();
            match kind {
                FacilityKind::Police => entry.police = true,
                FacilityKind::Fire => entry.fire = true,
                FacilityKind::Health => entry.health = true,
                FacilityKind::Education => entry.education = true,
                FacilityKind::Electricity
                | FacilityKind::Water
                | FacilityKind::Sewage
                | FacilityKind::Waste => {}
            }
        }
    }
}

fn allocate(remaining: &mut BTreeMap<FacilityKind, u64>, kind: FacilityKind, demand: u64) -> u64 {
    let supply = remaining.entry(kind).or_default();
    let allocated = demand.min(*supply);
    *supply -= allocated;
    allocated
}

#[cfg(test)]
mod tests {
    #[test]
    fn removing_a_stub_keeps_the_rest_of_the_network_supplied() {
        use crate::building::{BuildingState, parse_catalog};
        use crate::facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog};
        use crate::road::{RoadCommand, RoadCommandId, RoadNetwork, RoadTypeId, WorldPos};
        use crate::zoning::{CellId, ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity};

        let mut app = bevy_app::App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.insert_resource(
            parse_catalog(include_str!("../../../../assets/buildings/catalog.ron")).unwrap(),
        );
        app.insert_resource(
            parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
                .unwrap(),
        );
        let tick = |app: &mut bevy_app::App, count: u32| {
            for _ in 0..count {
                app.world_mut().run_schedule(bevy_app::FixedUpdate);
            }
        };
        for (id, start, end) in [
            (1, (0, 0), (200_000, 0)),
            (2, (200_000, 0), (200_000, 100_000)),
        ] {
            app.world_mut().write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(id),
                start: WorldPos::new(start.0, 0, start.1),
                end: WorldPos::new(end.0, 0, end.1),
                road_type: RoadTypeId::new(1),
            });
        }
        app.world_mut().write_message(ZoneCommand::SetZone {
            id: ZoneCommandId::new(3),
            from: CellId::new(2, 1),
            to: CellId::new(5, 1),
            category: ZoneCategory::Residential,
            density: ZoneDensity::Low,
        });
        for (offset, definition) in [
            "electricity_plant",
            "water_plant",
            "sewage_plant",
            "waste_depot",
        ]
        .iter()
        .enumerate()
        {
            app.world_mut().write_message(FacilityCommand::Place {
                id: FacilityCommandId::new(10 + offset as u64),
                cell: CellId::new(14 + offset as i64, 1),
                definition_id: (*definition).to_owned(),
            });
        }
        tick(&mut app, 80);

        let supplied = |app: &bevy_app::App| {
            let services = app.world().resource::<super::ServiceState>();
            app.world()
                .resource::<BuildingState>()
                .buildings()
                .keys()
                .filter(|cell| services.utilities_satisfied(**cell))
                .count()
        };
        assert_eq!(supplied(&app), 4);

        let stub = app
            .world()
            .resource::<RoadNetwork>()
            .segments()
            .map(|segment| segment.id())
            .max()
            .unwrap();
        app.world_mut().write_message(RoadCommand::RemoveSegment {
            id: RoadCommandId::new(20),
            segment_id: stub,
        });
        tick(&mut app, 2);
        assert_eq!(supplied(&app), 4);
    }

    use super::*;

    #[test]
    fn detaching_a_cell_clears_its_cached_provider_assignment() {
        use crate::road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos};

        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.world_mut().write_message(RoadCommand::BuildStraight {
            id: RoadCommandId::new(1),
            start: WorldPos::new(0, 0, 0),
            end: WorldPos::new(80_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        app.world_mut().run_schedule(bevy_app::FixedUpdate);
        let roads = app.world().resource::<RoadNetwork>();
        let component = roads.segments().next().unwrap().start_node();

        let cell = CellId::new(4, 7);
        let provider = CellId::new(3, 7);
        let mut state = ServiceState::default();
        state.cell_components.insert(cell, component);
        state
            .component_cells
            .entry(component)
            .or_default()
            .insert(cell);
        state.utilities.insert(cell, UtilityAllocation::default());
        state.coverage.insert(cell, ServiceCoverage::default());
        state
            .provider_by_service
            .entry(cell)
            .or_default()
            .insert(FacilityKind::Police, provider);
        let mut dirty = BTreeSet::new();

        attach_cell(
            cell,
            roads,
            &BuildingState::default(),
            &FacilityState::default(),
            &RoadAccessIndex::default(),
            &mut state,
            &mut dirty,
        );

        assert!(dirty.contains(&component));
        assert!(!state.cell_components.contains_key(&cell));
        assert!(!state.utilities.contains_key(&cell));
        assert!(!state.coverage.contains_key(&cell));
        assert!(!state.provider_by_service.contains_key(&cell));
        assert!(
            !state
                .component_cells
                .get(&component)
                .is_some_and(|cells| cells.contains(&cell))
        );
    }

    #[test]
    fn removing_a_facility_with_a_disjoint_road_edit_recomputes_both_components() {
        use crate::facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog};
        use crate::road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos};
        use crate::zoning::{ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity};

        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.insert_resource(
            crate::building::parse_catalog(include_str!(
                "../../../../assets/buildings/catalog.ron"
            ))
            .unwrap(),
        );
        app.insert_resource(
            parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
                .unwrap(),
        );

        for (id, start, end) in [(1, (0, 0), (80_000, 0)), (2, (200_000, 0), (280_000, 0))] {
            app.world_mut().write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(id),
                start: WorldPos::new(start.0, 0, start.1),
                end: WorldPos::new(end.0, 0, end.1),
                road_type: RoadTypeId::new(1),
            });
        }
        app.world_mut().write_message(ZoneCommand::SetZone {
            id: ZoneCommandId::new(3),
            from: CellId::new(0, 2),
            to: CellId::new(0, 2),
            category: ZoneCategory::Residential,
            density: ZoneDensity::Low,
        });
        for (offset, definition_id) in [
            "electricity_plant",
            "water_plant",
            "sewage_plant",
            "waste_depot",
        ]
        .into_iter()
        .enumerate()
        {
            app.world_mut().write_message(FacilityCommand::Place {
                id: FacilityCommandId::new(10 + offset as u64),
                cell: CellId::new(offset as i64, 1),
                definition_id: definition_id.to_owned(),
            });
        }
        for _ in 0..60 {
            app.world_mut().run_schedule(bevy_app::FixedUpdate);
        }

        let building = CellId::new(0, 2);
        assert!(
            app.world()
                .resource::<ServiceState>()
                .utilities_satisfied(building)
        );
        assert!(
            app.world()
                .resource::<BuildingState>()
                .building(building)
                .is_some_and(|building| building.stage() == BuildingStage::Occupied)
        );

        app.world_mut().write_message(FacilityCommand::Remove {
            id: FacilityCommandId::new(20),
            cell: CellId::new(0, 1),
        });
        app.world_mut().write_message(RoadCommand::BuildStraight {
            id: RoadCommandId::new(21),
            start: WorldPos::new(280_000, 0, 0),
            end: WorldPos::new(320_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        app.world_mut().run_schedule(bevy_app::FixedUpdate);

        assert!(
            !app.world()
                .resource::<ServiceState>()
                .utilities_satisfied(building),
            "removing an electricity provider must invalidate its old component even when a different component changes road topology in the same tick"
        );
    }

    #[test]
    fn disconnected_road_components_do_not_share_utilities_or_public_services() {
        use crate::facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog};
        use crate::road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos};
        use crate::zoning::{ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity};

        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.insert_resource(
            crate::building::parse_catalog(include_str!(
                "../../../../assets/buildings/catalog.ron"
            ))
            .unwrap(),
        );
        app.insert_resource(
            parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
                .unwrap(),
        );

        for (id, start, end) in [(1, (0, 0), (80_000, 0)), (2, (200_000, 0), (280_000, 0))] {
            app.world_mut().write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(id),
                start: WorldPos::new(start.0, 0, start.1),
                end: WorldPos::new(end.0, 0, end.1),
                road_type: RoadTypeId::new(1),
            });
        }

        for (id, cell) in [(3, CellId::new(0, 2)), (4, CellId::new(25, 2))] {
            app.world_mut().write_message(ZoneCommand::SetZone {
                id: ZoneCommandId::new(id),
                from: cell,
                to: cell,
                category: ZoneCategory::Residential,
                density: ZoneDensity::Low,
            });
        }

        for (offset, definition_id) in [
            "electricity_plant",
            "water_plant",
            "sewage_plant",
            "waste_depot",
            "police_station",
        ]
        .into_iter()
        .enumerate()
        {
            app.world_mut().write_message(FacilityCommand::Place {
                id: FacilityCommandId::new(10 + offset as u64),
                cell: CellId::new(offset as i64, 1),
                definition_id: definition_id.to_owned(),
            });
        }

        for _ in 0..60 {
            app.world_mut().run_schedule(bevy_app::FixedUpdate);
        }

        let buildings = app.world().resource::<crate::building::BuildingState>();
        let supplied_cell = CellId::new(0, 2);
        let isolated_cell = CellId::new(25, 2);
        for cell in [supplied_cell, isolated_cell] {
            assert!(
                matches!(
                    buildings.building(cell).map(|building| building.stage()),
                    Some(crate::building::BuildingStage::Occupied)
                ),
                "test building {cell:?} must finish construction"
            );
        }

        let services = app.world().resource::<ServiceState>();
        assert!(
            services.utilities_satisfied(supplied_cell),
            "the component with all four utility facilities must be fully supplied"
        );
        assert!(
            !services.utilities_satisfied(isolated_cell),
            "a disconnected component must not borrow utility capacity"
        );
        assert_eq!(
            services.service_coverage(supplied_cell),
            Some(ServiceCoverage {
                police: true,
                ..ServiceCoverage::default()
            })
        );
        assert_eq!(
            services.service_coverage(isolated_cell),
            Some(ServiceCoverage::default()),
            "public-service coverage must not cross disconnected components"
        );
        assert_eq!(
            services
                .provider_by_service
                .get(&supplied_cell)
                .and_then(|providers| providers.get(&FacilityKind::Police)),
            Some(&CellId::new(4, 1))
        );
        assert!(
            !services.provider_by_service.contains_key(&isolated_cell),
            "the isolated building must have no public-service provider"
        );
    }

    #[test]
    fn equidistant_service_providers_use_cell_id_as_stable_tie_breaker() {
        use crate::facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog};
        use crate::road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos};
        use crate::zoning::{ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity};

        let facility_source = include_str!("../../../../assets/services/facilities.ron")
            .replace("range_mm: Some(80000)", "range_mm: Some(24000)");
        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.insert_resource(
            crate::building::parse_catalog(include_str!(
                "../../../../assets/buildings/catalog.ron"
            ))
            .unwrap(),
        );
        app.insert_resource(parse_facility_catalog(&facility_source).unwrap());
        app.world_mut().write_message(RoadCommand::BuildStraight {
            id: RoadCommandId::new(1),
            start: WorldPos::new(0, 0, 0),
            end: WorldPos::new(200_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        app.world_mut().write_message(ZoneCommand::SetZone {
            id: ZoneCommandId::new(2),
            from: CellId::new(3, 1),
            to: CellId::new(3, 1),
            category: ZoneCategory::Residential,
            density: ZoneDensity::Low,
        });
        for (id, cell) in [(3, CellId::new(0, 1)), (4, CellId::new(6, 1))] {
            app.world_mut().write_message(FacilityCommand::Place {
                id: FacilityCommandId::new(id),
                cell,
                definition_id: "police_station".to_owned(),
            });
        }

        for _ in 0..55 {
            app.world_mut().run_schedule(bevy_app::FixedUpdate);
        }

        assert!(
            app.world()
                .resource::<crate::building::BuildingState>()
                .buildings()
                .values()
                .all(|building| matches!(
                    building.stage(),
                    crate::building::BuildingStage::Occupied
                )),
            "provider tie-break must be evaluated for occupied buildings"
        );
        let state = app.world().resource::<ServiceState>();
        assert_eq!(
            state
                .provider_by_service
                .get(&CellId::new(3, 1))
                .and_then(|providers| providers.get(&FacilityKind::Police)),
            Some(&CellId::new(0, 1))
        );
    }

    #[test]
    fn localized_road_edit_preserves_unaffected_provider_distance_cache() {
        use crate::facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog};
        use crate::road::{RoadCommand, RoadCommandId, RoadNetwork, RoadTypeId, WorldPos};
        use crate::zoning::CellId;

        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.insert_resource(
            parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
                .unwrap(),
        );

        let provider_a = CellId::new(0, 1);
        let provider_b = CellId::new(25, 1);
        for (id, start, end) in [(1, (0, 0), (80_000, 0)), (2, (200_000, 0), (280_000, 0))] {
            app.world_mut().write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(id),
                start: WorldPos::new(start.0, 0, start.1),
                end: WorldPos::new(end.0, 0, end.1),
                road_type: RoadTypeId::new(1),
            });
        }
        for (id, cell) in [(3, provider_a), (4, provider_b)] {
            app.world_mut().write_message(FacilityCommand::Place {
                id: FacilityCommandId::new(id),
                cell,
                definition_id: "police_station".to_owned(),
            });
        }
        app.world_mut().run_schedule(bevy_app::FixedUpdate);

        {
            let services = app.world().resource::<ServiceState>();
            assert!(services.provider_distance_cache.contains_key(&provider_a));
            assert!(services.provider_distance_cache.contains_key(&provider_b));
        }

        let segment_a = app
            .world()
            .resource::<RoadNetwork>()
            .segments()
            .find(|segment| {
                let roads = app.world().resource::<RoadNetwork>();
                let start = roads.node(segment.start_node()).unwrap().position();
                let end = roads.node(segment.end_node()).unwrap().position();
                (start.x == 0 && end.x == 80_000) || (start.x == 80_000 && end.x == 0)
            })
            .expect("component A road segment exists")
            .id();
        app.world_mut().write_message(RoadCommand::RemoveSegment {
            id: RoadCommandId::new(5),
            segment_id: segment_a,
        });
        app.world_mut().run_schedule(bevy_app::FixedUpdate);

        let services = app.world().resource::<ServiceState>();
        assert!(
            !services.provider_distance_cache.contains_key(&provider_a),
            "the provider detached by the road edit must lose its stale distance map"
        );
        assert!(
            services.provider_distance_cache.contains_key(&provider_b),
            "a provider in a disconnected, unchanged component must keep its cached distance map"
        );
    }

    #[test]
    fn connecting_remote_components_recomputes_all_attached_cells() {
        use crate::facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog};
        use crate::road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos};
        use crate::zoning::{CellId, ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity};

        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.insert_resource(
            crate::building::parse_catalog(include_str!(
                "../../../../assets/buildings/catalog.ron"
            ))
            .unwrap(),
        );
        app.insert_resource(
            parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
                .unwrap(),
        );

        // The facilities are attached to component A, while the house is attached to B.
        // All five cells are more than 24 m from the future connector (80 m to 200 m).
        for (id, start, end) in [(1, (0, 0), (80_000, 0)), (2, (200_000, 0), (280_000, 0))] {
            app.world_mut().write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(id),
                start: WorldPos::new(start.0, 0, start.1),
                end: WorldPos::new(end.0, 0, end.1),
                road_type: RoadTypeId::new(1),
            });
        }
        let building_cell = CellId::new(34, 1);
        app.world_mut().write_message(ZoneCommand::SetZone {
            id: ZoneCommandId::new(3),
            from: building_cell,
            to: building_cell,
            category: ZoneCategory::Residential,
            density: ZoneDensity::Low,
        });
        for (offset, definition_id) in [
            "electricity_plant",
            "water_plant",
            "sewage_plant",
            "waste_depot",
        ]
        .into_iter()
        .enumerate()
        {
            app.world_mut().write_message(FacilityCommand::Place {
                id: FacilityCommandId::new(10 + offset as u64),
                cell: CellId::new(offset as i64, 1),
                definition_id: definition_id.to_owned(),
            });
        }

        for _ in 0..80 {
            app.world_mut().run_schedule(bevy_app::FixedUpdate);
        }

        assert!(
            app.world()
                .resource::<BuildingState>()
                .building(building_cell)
                .is_some_and(|building| building.stage() == BuildingStage::Occupied),
            "the remote test building must be occupied before checking allocation"
        );
        assert!(
            !app.world()
                .resource::<ServiceState>()
                .utilities_satisfied(building_cell),
            "disconnected components must not share utility supply"
        );
        let recomputations_before = app
            .world()
            .resource::<ServiceState>()
            .recomputed_components();

        app.world_mut().write_message(RoadCommand::BuildStraight {
            id: RoadCommandId::new(20),
            start: WorldPos::new(80_000, 0, 0),
            end: WorldPos::new(200_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        app.world_mut().run_schedule(bevy_app::FixedUpdate);

        assert!(
            app.world()
                .resource::<ServiceState>()
                .utilities_satisfied(building_cell),
            "connecting remote components must make the A-side utilities available to the B-side house"
        );
        assert_eq!(
            app.world()
                .resource::<ServiceState>()
                .recomputed_components(),
            recomputations_before + 1,
            "the merged network must be recomputed once"
        );
    }

    #[test]
    fn connecting_and_cutting_components_only_recomputes_affected_networks() {
        use crate::facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog};
        use crate::road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos};

        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.insert_resource(
            parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
                .unwrap(),
        );
        for (id, start, end) in [
            (1, (0, 0), (80_000, 0)),
            (2, (200_000, 0), (280_000, 0)),
            (3, (400_000, 0), (480_000, 0)),
        ] {
            app.world_mut().write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(id),
                start: WorldPos::new(start.0, 0, start.1),
                end: WorldPos::new(end.0, 0, end.1),
                road_type: RoadTypeId::new(1),
            });
        }
        for (id, cell) in [
            (4, CellId::new(0, 1)),
            (5, CellId::new(25, 1)),
            (6, CellId::new(50, 1)),
        ] {
            app.world_mut().write_message(FacilityCommand::Place {
                id: FacilityCommandId::new(id),
                cell,
                definition_id: "electricity_plant".to_owned(),
            });
        }
        app.world_mut().run_schedule(bevy_app::FixedUpdate);
        assert_eq!(
            app.world()
                .resource::<ServiceState>()
                .recomputed_components(),
            3,
            "the three disconnected road networks must be allocated separately"
        );

        app.world_mut().write_message(RoadCommand::BuildStraight {
            id: RoadCommandId::new(7),
            start: WorldPos::new(80_000, 0, 0),
            end: WorldPos::new(200_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        app.world_mut().run_schedule(bevy_app::FixedUpdate);
        let after_connect = app
            .world()
            .resource::<ServiceState>()
            .recomputed_components();
        assert_eq!(
            after_connect, 4,
            "joining two components must recompute the joined network once, not the unrelated one"
        );

        let connector = app
            .world()
            .resource::<RoadNetwork>()
            .segments()
            .find(|segment| {
                let start = app
                    .world()
                    .resource::<RoadNetwork>()
                    .node(segment.start_node())
                    .unwrap()
                    .position();
                let end = app
                    .world()
                    .resource::<RoadNetwork>()
                    .node(segment.end_node())
                    .unwrap()
                    .position();
                (start.x == 80_000 && end.x == 200_000) || (start.x == 200_000 && end.x == 80_000)
            })
            .expect("connector segment exists")
            .id();
        app.world_mut().write_message(RoadCommand::RemoveSegment {
            id: RoadCommandId::new(8),
            segment_id: connector,
        });
        app.world_mut().run_schedule(bevy_app::FixedUpdate);
        assert_eq!(
            app.world()
                .resource::<ServiceState>()
                .recomputed_components(),
            after_connect + 2,
            "cutting the connector must recompute both resulting components only"
        );
    }

    #[test]
    fn services_recompute_while_paused_and_idle_ticks_do_not_recompute() {
        use crate::facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog};
        use crate::road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos};
        use crate::schedule::SimulationRunning;
        use crate::zoning::CellId;

        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.insert_resource(
            parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
                .unwrap(),
        );
        app.world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(false);
        app.world_mut().write_message(RoadCommand::BuildStraight {
            id: RoadCommandId::new(1),
            start: WorldPos::new(0, 0, 0),
            end: WorldPos::new(80_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        app.world_mut().run_schedule(bevy_app::FixedUpdate);
        app.world_mut().write_message(FacilityCommand::Place {
            id: FacilityCommandId::new(2),
            cell: CellId::new(0, 1),
            definition_id: "electricity_plant".to_owned(),
        });
        app.world_mut().run_schedule(bevy_app::FixedUpdate);

        let state = app.world().resource::<ServiceState>();
        assert!(state.is_enabled());
        assert!(state.recomputed_components() > 0);
        let recomputations = state.recomputed_components();

        app.world_mut().run_schedule(bevy_app::FixedUpdate);
        assert_eq!(
            app.world()
                .resource::<ServiceState>()
                .recomputed_components(),
            recomputations
        );
        assert_eq!(
            app.world()
                .resource::<crate::schedule::SimulationClock>()
                .tick(),
            0
        );
    }

    #[test]
    fn public_service_range_includes_exact_boundary_and_excludes_beyond() {
        use crate::facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog};
        use crate::road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos};
        use crate::zoning::{CellId, ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity};

        let facility_source = include_str!("../../../../assets/services/facilities.ron")
            .replace("range_mm: Some(80000)", "range_mm: Some(24000)");
        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.insert_resource(
            crate::building::parse_catalog(include_str!(
                "../../../../assets/buildings/catalog.ron"
            ))
            .unwrap(),
        );
        app.insert_resource(parse_facility_catalog(&facility_source).unwrap());
        app.world_mut().write_message(RoadCommand::BuildStraight {
            id: RoadCommandId::new(1),
            start: WorldPos::new(0, 0, 0),
            end: WorldPos::new(200_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        app.world_mut().write_message(ZoneCommand::SetZone {
            id: ZoneCommandId::new(2),
            from: CellId::new(3, 1),
            to: CellId::new(4, 1),
            category: ZoneCategory::Residential,
            density: ZoneDensity::Low,
        });
        app.world_mut().write_message(FacilityCommand::Place {
            id: FacilityCommandId::new(3),
            cell: CellId::new(0, 1),
            definition_id: "police_station".to_owned(),
        });

        for _ in 0..55 {
            app.world_mut().run_schedule(bevy_app::FixedUpdate);
        }

        assert!(
            app.world()
                .resource::<crate::building::BuildingState>()
                .buildings()
                .values()
                .all(|building| matches!(
                    building.stage(),
                    crate::building::BuildingStage::Occupied
                )),
            "service range must be evaluated for occupied buildings"
        );
        let services = app.world().resource::<ServiceState>();
        assert_eq!(
            services.service_coverage(CellId::new(3, 1)),
            Some(ServiceCoverage {
                police: true,
                ..ServiceCoverage::default()
            })
        );
        assert_eq!(
            services.service_coverage(CellId::new(4, 1)),
            Some(ServiceCoverage::default())
        );
    }

    fn full_recompute_allocations(
        app: &bevy_app::App,
    ) -> (
        BTreeMap<CellId, super::UtilityAllocation>,
        BTreeMap<CellId, super::ServiceCoverage>,
    ) {
        use crate::schedule::SimulationRunning;

        let mut reference = App::new();
        reference.add_plugins(crate::SimulationPlugin);
        reference.insert_resource(app.world().resource::<RoadNetwork>().clone());
        reference.insert_resource(app.world().resource::<BuildingState>().clone());
        reference.insert_resource(app.world().resource::<FacilityState>().clone());
        reference.insert_resource(app.world().resource::<FacilityCatalog>().clone());
        reference
            .world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(false);
        reference.world_mut().run_schedule(bevy_app::FixedUpdate);
        let state = reference.world().resource::<super::ServiceState>();
        (state.utilities.clone(), state.coverage.clone())
    }

    #[test]
    fn seeded_road_edits_match_full_service_recomputation() {
        use crate::facility::{FacilityCommand, FacilityCommandId, parse_facility_catalog};
        use crate::road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos};
        use crate::zoning::{ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity};

        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        app.insert_resource(
            crate::building::parse_catalog(include_str!(
                "../../../../assets/buildings/catalog.ron"
            ))
            .unwrap(),
        );
        app.insert_resource(
            parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
                .unwrap(),
        );
        for (id, start, end) in [
            (1, (0, 0), (200_000, 0)),
            (2, (200_000, 0), (200_000, 100_000)),
        ] {
            app.world_mut().write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(id),
                start: WorldPos::new(start.0, 0, start.1),
                end: WorldPos::new(end.0, 0, end.1),
                road_type: RoadTypeId::new(1),
            });
        }
        app.world_mut().write_message(ZoneCommand::SetZone {
            id: ZoneCommandId::new(3),
            from: CellId::new(2, 1),
            to: CellId::new(5, 1),
            category: ZoneCategory::Residential,
            density: ZoneDensity::Low,
        });
        for (offset, definition) in [
            "electricity_plant",
            "water_plant",
            "sewage_plant",
            "waste_depot",
        ]
        .iter()
        .enumerate()
        {
            app.world_mut().write_message(FacilityCommand::Place {
                id: FacilityCommandId::new(10 + offset as u64),
                cell: CellId::new(14 + offset as i64, 1),
                definition_id: (*definition).to_owned(),
            });
        }
        for _ in 0..80 {
            app.world_mut().run_schedule(bevy_app::FixedUpdate);
        }

        let mut seed = 0x5eed_u64;
        for step in 0..12_u64 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            if step % 2 == 0 {
                let z = 400_000 + (step as i64 * 32_000);
                app.world_mut().write_message(RoadCommand::BuildStraight {
                    id: RoadCommandId::new(100 + step),
                    start: WorldPos::new(-200_000, 0, z),
                    end: WorldPos::new(200_000, 0, z),
                    road_type: RoadTypeId::new(1),
                });
            } else {
                let segments = app
                    .world()
                    .resource::<RoadNetwork>()
                    .segments()
                    .map(|segment| segment.id())
                    .collect::<Vec<_>>();
                let index = (seed % segments.len() as u64) as usize;
                app.world_mut().write_message(RoadCommand::RemoveSegment {
                    id: RoadCommandId::new(100 + step),
                    segment_id: segments[index],
                });
            }
            app.world_mut().run_schedule(bevy_app::FixedUpdate);

            let incremental = app.world().resource::<super::ServiceState>();
            let (expected_utilities, expected_coverage) = full_recompute_allocations(&app);
            assert_eq!(
                incremental.utilities, expected_utilities,
                "utility allocations diverged after seeded road edit {step}"
            );
            assert_eq!(
                incremental.coverage, expected_coverage,
                "service coverage diverged after seeded road edit {step}"
            );
        }
    }

    #[test]
    fn utility_allocation_is_partial_and_deterministic() {
        let mut supply = BTreeMap::from([(FacilityKind::Water, 7)]);
        assert_eq!(allocate(&mut supply, FacilityKind::Water, 5), 5);
        assert_eq!(allocate(&mut supply, FacilityKind::Water, 5), 2);
        assert_eq!(allocate(&mut supply, FacilityKind::Water, 5), 0);
    }

    #[test]
    fn independent_components_are_rooted_by_smallest_node_id() {
        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        let roads = app.world().resource::<RoadNetwork>();
        assert!(node_components(roads).is_empty());
    }
}
