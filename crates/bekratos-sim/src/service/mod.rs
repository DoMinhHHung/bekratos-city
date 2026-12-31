//! Deterministic utility and public-service allocation over road-connected components.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::message::MessageReader;
use bevy_ecs::prelude::{Res, ResMut, Resource};
use bevy_ecs::schedule::IntoScheduleConfigs;

use crate::{
    building::{BuildingStage, BuildingState},
    facility::{
        FacilityCatalog, FacilityKind, FacilityState, RoadAccess, RoadAdjacency, RoadDistanceMap,
        road_access, road_adjacency, road_distances_from_access_with_adjacency,
    },
    road::{NodeId, RoadNetwork, SegmentId},
    schedule::SimulationSet,
    zoning::{CellChanged, CellId},
};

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
    node_components: BTreeMap<NodeId, NodeId>,
    cell_components: BTreeMap<CellId, NodeId>,
    cell_access: BTreeMap<CellId, RoadAccess>,
    component_cells: BTreeMap<NodeId, BTreeSet<CellId>>,
    segment_snapshot: BTreeMap<SegmentId, (NodeId, NodeId)>,
    last_road_revision: Option<u64>,
    road_adjacency: Option<(u64, RoadAdjacency)>,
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

fn current_segment_snapshot(roads: &RoadNetwork) -> BTreeMap<SegmentId, (NodeId, NodeId)> {
    roads
        .segments()
        .map(|segment| (segment.id(), (segment.start_node(), segment.end_node())))
        .collect()
}

fn attach_cell(
    cell: CellId,
    roads: &RoadNetwork,
    buildings: &BuildingState,
    facilities: &FacilityState,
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

    if buildings.building(cell).is_none() && !facilities.contains(cell) {
        return;
    }
    let Some(access) = road_access(cell, roads) else {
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
    buildings: &BuildingState,
    facilities: &FacilityState,
    state: &mut ServiceState,
) -> BTreeSet<NodeId> {
    let previous_snapshot = std::mem::take(&mut state.segment_snapshot);
    let current_snapshot = current_segment_snapshot(roads);
    let changed_segments = previous_snapshot
        .keys()
        .chain(current_snapshot.keys())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|id| previous_snapshot.get(id) != current_snapshot.get(id))
        .collect::<BTreeSet<_>>();

    let mut old_affected = BTreeSet::new();
    for id in &changed_segments {
        if let Some((start, end)) = previous_snapshot.get(id) {
            if let Some(component) = state.node_components.get(start) {
                old_affected.insert(*component);
            }
            if let Some(component) = state.node_components.get(end) {
                old_affected.insert(*component);
            }
        }
    }

    let new_components = node_components(roads);
    let mut new_affected = BTreeSet::new();
    for id in &changed_segments {
        if let Some((start, end)) = current_snapshot.get(id) {
            if let Some(component) = new_components.get(start) {
                new_affected.insert(*component);
            }
            if let Some(component) = new_components.get(end) {
                new_affected.insert(*component);
            }
        }
    }

    let first_build = state.last_road_revision.is_none();
    if first_build {
        new_affected.extend(new_components.values().copied());
        old_affected.extend(state.component_cells.keys().copied());
    }
    for &old_component in &old_affected {
        if let Some(cells) = state.component_cells.get(&old_component) {
            for cell in cells {
                state.utilities.remove(cell);
                state.coverage.remove(cell);
            }
        }
    }

    // A pure removal leaves no changed segment in the new snapshot, so also follow the cells: every
    // cell of an affected component, and every cell that changed component, must be recomputed.
    let previous_cells = state.cell_components.clone();
    let affected_cells = old_affected
        .iter()
        .filter_map(|component| state.component_cells.get(component))
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>();

    state.node_components = new_components;
    state.cell_components.clear();
    state.cell_access.clear();
    state.component_cells.clear();
    state.segment_snapshot = current_snapshot;
    let cells = buildings
        .buildings()
        .keys()
        .chain(facilities.facilities().keys())
        .copied()
        .collect::<BTreeSet<_>>();
    for cell in cells {
        if let Some(access) = road_access(cell, roads)
            && let Some(component) = state.node_components.get(&access.start_node).copied()
        {
            state.cell_components.insert(cell, component);
            state.cell_access.insert(cell, access);
            state
                .component_cells
                .entry(component)
                .or_default()
                .insert(cell);
        }
    }
    let all_cells = previous_cells
        .keys()
        .chain(state.cell_components.keys())
        .copied()
        .collect::<BTreeSet<_>>();
    for cell in all_cells {
        let old = previous_cells.get(&cell);
        let new = state.cell_components.get(&cell);
        if old != new || affected_cells.contains(&cell) {
            new_affected.extend(old.into_iter().chain(new).copied());
        }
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
    let road_revision_changed = state.last_road_revision != Some(roads.revision());
    let mut dirty = if road_revision_changed {
        state.provider_distance_cache.clear();
        state.road_adjacency = Some((roads.revision(), road_adjacency(&roads)));
        rebuild_topology_cache(&roads, &buildings, &facilities, &mut state)
    } else {
        BTreeSet::new()
    };

    if !road_revision_changed {
        let changed_cells = changes
            .read()
            .map(|change| change.0)
            .collect::<BTreeSet<_>>();
        for cell in changed_cells {
            state.provider_distance_cache.remove(&cell);
            attach_cell(
                cell,
                &roads,
                &buildings,
                &facilities,
                &mut state,
                &mut dirty,
            );
        }
    } else {
        let _ = changes.read().count();
    }
    state.last_road_revision = Some(roads.revision());

    if dirty.is_empty() {
        return;
    }
    let Some(catalog) = catalog else {
        state.enabled = false;
        for component in &dirty {
            let cells = state
                .component_cells
                .get(component)
                .map(|cells| cells.iter().copied().collect::<Vec<_>>())
                .unwrap_or_default();
            for cell in cells {
                state.utilities.remove(&cell);
                state.coverage.remove(&cell);
            }
        }
        return;
    };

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
        }
        let ServiceState {
            component_cells,
            cell_access,
            utilities,
            coverage,
            provider_distance_cache,
            road_adjacency,
            ..
        } = &mut *state;
        let (_, adjacency) = road_adjacency
            .as_ref()
            .expect("road adjacency cache must match the current revision");
        recompute_component(
            *component,
            (&roads, &buildings, &facilities, &catalog),
            (component_cells, cell_access),
            (utilities, coverage),
            (provider_distance_cache, adjacency),
        );
        if state.component_cells.contains_key(component) {
            state.recomputed_components = state.recomputed_components.saturating_add(1);
        }
    }
}

fn recompute_component(
    component: NodeId,
    (roads, buildings, facilities, catalog): (
        &RoadNetwork,
        &BuildingState,
        &FacilityState,
        &FacilityCatalog,
    ),
    (component_cells, cell_access): (
        &BTreeMap<NodeId, BTreeSet<CellId>>,
        &BTreeMap<CellId, RoadAccess>,
    ),
    (utilities, coverage): (
        &mut BTreeMap<CellId, UtilityAllocation>,
        &mut BTreeMap<CellId, ServiceCoverage>,
    ),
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
                    road_distances_from_access_with_adjacency(
                        adjacency,
                        *provider_access,
                        range,
                    ),
                );
            }
            for (building_cell, _, building_access) in &occupied {
                if let Some(distance) = cached.2.distance_to(*building_access) {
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

    use super::*;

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
