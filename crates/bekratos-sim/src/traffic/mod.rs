//! Deterministic, incremental employment allocation and derived road traffic.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Bound;

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::message::MessageReader;
use bevy_ecs::prelude::{Res, ResMut, Resource};
use bevy_ecs::schedule::IntoScheduleConfigs;

use crate::{
    building::{BuildingStage, BuildingState},
    facility::{RoadAccess, RoadAccessIndex, build_road_access_index, road_access_with_index},
    road::{NodeId, RoadNetwork, SegmentId},
    schedule::SimulationSet,
    zoning::{CellChanged, CellId, ZoneCategory},
};

pub const TRAFFIC_HOME_BUDGET_PER_TICK: usize = 64;
pub const TRAFFIC_NODE_EXPANSION_BUDGET_PER_TICK: usize = 16_384;
pub const TRAFFIC_SEGMENT_CAPACITY: u64 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TrafficClass {
    Free,
    Busy,
    Congested,
}

pub const fn classify_traffic(flow: u64) -> TrafficClass {
    if flow < TRAFFIC_SEGMENT_CAPACITY / 2 {
        TrafficClass::Free
    } else if flow < TRAFFIC_SEGMENT_CAPACITY * 9 / 10 {
        TrafficClass::Busy
    } else {
        TrafficClass::Congested
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Employment {
    pub employed: u64,
    pub unemployed: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrafficTotals {
    pub workers: u64,
    pub employed: u64,
    pub unemployed: u64,
}

#[derive(Debug, Clone, Copy)]
struct Edge {
    to: NodeId,
    segment: SegmentId,
    length_mm: u64,
}

#[derive(Debug, Clone, Default)]
struct RoadComponent {
    adjacency: BTreeMap<NodeId, Vec<Edge>>,
    segments: BTreeSet<SegmentId>,
}

#[derive(Debug, Clone)]
struct TrafficTopology {
    revision: u64,
    node_components: BTreeMap<NodeId, NodeId>,
    segment_snapshot:
        BTreeMap<SegmentId, (NodeId, NodeId, crate::road::WorldPos, crate::road::WorldPos)>,
    access_index: RoadAccessIndex,
    components: BTreeMap<NodeId, RoadComponent>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct AccessKey {
    segment: SegmentId,
    offset_mm: u64,
}

impl From<RoadAccess> for AccessKey {
    fn from(access: RoadAccess) -> Self {
        Self {
            segment: access.segment_id,
            offset_mm: access.offset_mm,
        }
    }
}

#[derive(Debug, Clone)]
struct Home {
    cell: CellId,
    workers: u64,
    access: RoadAccess,
}

#[derive(Debug, Clone)]
struct Job {
    cell: CellId,
    capacity: u64,
    access: RoadAccess,
}

#[derive(Debug, Clone, Copy)]
struct JobEndpoint {
    cell: CellId,
    access: RoadAccess,
    at_start: bool,
}

#[derive(Debug, Clone, Copy)]
enum CandidateRoute {
    Direct,
    Via { node: NodeId, at_start: bool },
}

#[derive(Debug, Clone)]
struct Candidate {
    distance_mm: u64,
    cell: CellId,
    access: RoadAccess,
    route: CandidateRoute,
}

#[derive(Debug, Clone, Default)]
struct SearchTree {
    distances: BTreeMap<NodeId, u64>,
    roots: BTreeMap<NodeId, NodeId>,
    predecessors: BTreeMap<NodeId, (NodeId, SegmentId)>,
    frontier: BTreeSet<(u64, NodeId)>,
}

#[derive(Debug, Clone)]
struct SearchCache {
    road_revision: u64,
    component_generation: u64,
    source: RoadAccess,
    tree: SearchTree,
    candidates: BTreeMap<(u64, CellId), Candidate>,
    candidate_by_cell: BTreeMap<CellId, (u64, CellId)>,
    cursor: Option<(u64, CellId)>,
}

impl SearchCache {
    fn new(
        road_revision: u64,
        component_generation: u64,
        source: RoadAccess,
        jobs: &[Job],
    ) -> Self {
        let mut cache = Self {
            road_revision,
            component_generation,
            source,
            tree: SearchTree::default(),
            candidates: BTreeMap::new(),
            candidate_by_cell: BTreeMap::new(),
            cursor: None,
        };
        cache.seed_node(source.start_node, source.offset_mm);
        cache.seed_node(
            source.end_node,
            source.length_mm.saturating_sub(source.offset_mm),
        );

        for job in jobs {
            if job.access.segment_id == source.segment_id {
                cache.insert_candidate(Candidate {
                    distance_mm: source.offset_mm.abs_diff(job.access.offset_mm),
                    cell: job.cell,
                    access: job.access,
                    route: CandidateRoute::Direct,
                });
            }
        }
        cache
    }

    fn seed_node(&mut self, node: NodeId, distance: u64) {
        let replace = self
            .tree
            .distances
            .get(&node)
            .is_none_or(|known| distance < *known);
        if replace {
            if let Some(previous) = self.tree.distances.insert(node, distance) {
                self.tree.frontier.remove(&(previous, node));
            }
            self.tree.roots.insert(node, node);
            self.tree.frontier.insert((distance, node));
        }
    }

    fn route_to_node(&self, node: NodeId) -> Option<Vec<SegmentId>> {
        let root = *self.tree.roots.get(&node)?;
        let initial_partial = if root == self.source.start_node {
            self.source.offset_mm
        } else if root == self.source.end_node {
            self.source.length_mm.saturating_sub(self.source.offset_mm)
        } else {
            return None;
        };

        let mut route = Vec::new();
        if initial_partial > 0 {
            route.push(self.source.segment_id);
        }
        let mut reversed = Vec::new();
        let mut current = node;
        while current != root {
            let (previous, segment) = self.tree.predecessors.get(&current).copied()?;
            reversed.push(segment);
            current = previous;
        }
        reversed.reverse();
        route.extend(reversed);
        Some(route)
    }

    fn route_for_candidate(&self, candidate: &Candidate) -> Option<Vec<SegmentId>> {
        match candidate.route {
            CandidateRoute::Direct => Some(if candidate.distance_mm == 0 {
                Vec::new()
            } else {
                vec![self.source.segment_id]
            }),
            CandidateRoute::Via { node, at_start } => {
                let mut route = self.route_to_node(node)?;
                let target_partial = if at_start {
                    candidate.access.offset_mm
                } else {
                    candidate
                        .access
                        .length_mm
                        .saturating_sub(candidate.access.offset_mm)
                };
                if target_partial > 0 && route.last().copied() != Some(candidate.access.segment_id)
                {
                    route.push(candidate.access.segment_id);
                }
                Some(route)
            }
        }
    }

    fn insert_candidate(&mut self, candidate: Candidate) {
        let key = (candidate.distance_mm, candidate.cell);
        if let Some(previous_key) = self.candidate_by_cell.get(&candidate.cell).copied() {
            let Some(previous) = self.candidates.get(&previous_key).cloned() else {
                return;
            };
            let replace = if key.0 != previous_key.0 {
                key.0 < previous_key.0
            } else {
                let new_route = self.route_for_candidate(&candidate).unwrap_or_default();
                let old_route = self.route_for_candidate(&previous).unwrap_or_default();
                new_route < old_route
            };
            if !replace {
                return;
            }
            self.candidates.remove(&previous_key);
            if self.cursor == Some(previous_key) {
                self.cursor = Some(key);
            }
        }
        self.candidate_by_cell.insert(candidate.cell, key);
        self.candidates.insert(key, candidate);
        if self.cursor.is_none_or(|cursor| key < cursor) {
            self.cursor = Some(key);
        }
    }

    fn normalize_cursor(&mut self) {
        if self
            .cursor
            .is_some_and(|key| !self.candidates.contains_key(&key))
        {
            self.cursor = None;
        }
        if self.cursor.is_none() {
            self.cursor = self.candidates.keys().next().copied();
        }
    }

    fn next_candidate_key(&self, key: (u64, CellId)) -> Option<(u64, CellId)> {
        self.candidates
            .range((Bound::Excluded(key), Bound::Unbounded))
            .next()
            .map(|(next, _)| *next)
    }

    fn candidate_boundary(
        &mut self,
        remaining_jobs: &BTreeMap<CellId, u64>,
        required_workers: u64,
    ) -> Option<u64> {
        self.normalize_cursor();
        let start = self.cursor?;
        let mut available = 0_u64;
        for ((distance, cell), _) in self.candidates.range(start..) {
            available = available.saturating_add(remaining_jobs.get(cell).copied().unwrap_or(0));
            if available >= required_workers {
                return Some(*distance);
            }
        }
        None
    }

    fn advance_until_ready(
        &mut self,
        graph: &RoadComponent,
        jobs_by_endpoint: &BTreeMap<NodeId, Vec<JobEndpoint>>,
        remaining_jobs: &BTreeMap<CellId, u64>,
        required_workers: u64,
        max_expansions: usize,
    ) -> (bool, usize) {
        let mut expansions = 0_usize;
        loop {
            if let Some(boundary) = self.candidate_boundary(remaining_jobs, required_workers) {
                if self
                    .tree
                    .frontier
                    .first()
                    .is_none_or(|(distance, _)| *distance > boundary)
                {
                    return (true, expansions);
                }
            } else if self.tree.frontier.is_empty() {
                return (true, expansions);
            }

            if self.tree.frontier.is_empty() {
                return (true, expansions);
            }
            if expansions >= max_expansions {
                return (false, expansions);
            }

            let (distance, node) = self
                .tree
                .frontier
                .pop_first()
                .expect("frontier is not empty");
            if self.tree.distances.get(&node).copied() != Some(distance) {
                continue;
            }
            expansions += 1;

            if let Some(endpoints) = jobs_by_endpoint.get(&node) {
                for endpoint in endpoints {
                    if remaining_jobs.get(&endpoint.cell).copied().unwrap_or(0) == 0 {
                        continue;
                    }
                    let partial = if endpoint.at_start {
                        endpoint.access.offset_mm
                    } else {
                        endpoint
                            .access
                            .length_mm
                            .saturating_sub(endpoint.access.offset_mm)
                    };
                    self.insert_candidate(Candidate {
                        distance_mm: distance.saturating_add(partial),
                        cell: endpoint.cell,
                        access: endpoint.access,
                        route: CandidateRoute::Via {
                            node,
                            at_start: endpoint.at_start,
                        },
                    });
                }
            }

            for edge in graph.adjacency.get(&node).into_iter().flatten() {
                let candidate_distance = distance.saturating_add(edge.length_mm);
                let replace = match self.tree.distances.get(&edge.to).copied() {
                    None => true,
                    Some(known) if candidate_distance < known => true,
                    Some(known) if candidate_distance == known => {
                        let mut candidate_route = self.route_to_node(node).unwrap_or_default();
                        if candidate_route.last().copied() != Some(edge.segment) {
                            candidate_route.push(edge.segment);
                        }
                        let previous_route = self.route_to_node(edge.to).unwrap_or_default();
                        candidate_route < previous_route
                    }
                    _ => false,
                };
                if replace {
                    if let Some(previous) = self.tree.distances.insert(edge.to, candidate_distance)
                    {
                        self.tree.frontier.remove(&(previous, edge.to));
                    }
                    let root = self.tree.roots[&node];
                    self.tree.roots.insert(edge.to, root);
                    self.tree.predecessors.insert(edge.to, (node, edge.segment));
                    self.tree.frontier.insert((candidate_distance, edge.to));
                }
            }
        }
    }

    fn consume(
        &mut self,
        home: &Home,
        mut workers_left: u64,
        remaining_jobs: &mut BTreeMap<CellId, u64>,
        remaining_job_capacity: &mut u64,
        publication: &mut TrafficPublication,
    ) {
        self.normalize_cursor();
        while workers_left > 0 {
            let Some(key) = self.cursor else {
                break;
            };
            let Some(candidate) = self.candidates.get(&key).cloned() else {
                self.cursor = self.next_candidate_key(key);
                continue;
            };
            let available = remaining_jobs.get(&candidate.cell).copied().unwrap_or(0);
            if available == 0 {
                self.cursor = self.next_candidate_key(key);
                continue;
            }

            let assigned = available.min(workers_left);
            let route = self.route_for_candidate(&candidate).unwrap_or_default();
            remaining_jobs.insert(candidate.cell, available - assigned);
            *remaining_job_capacity = remaining_job_capacity.saturating_sub(assigned);
            workers_left -= assigned;

            let employment = publication.employment.entry(home.cell).or_default();
            employment.employed = employment.employed.saturating_add(assigned);
            let job_workers = publication
                .job_assignments
                .entry(candidate.cell)
                .or_default();
            *job_workers = job_workers.saturating_add(assigned);
            for segment in route {
                let flow = publication.segment_flows.entry(segment).or_default();
                *flow = flow.saturating_add(assigned);
            }

            if assigned == available {
                self.cursor = self.next_candidate_key(key);
            }
        }

        let employment = publication.employment.entry(home.cell).or_default();
        employment.unemployed = workers_left;
    }
}

#[derive(Debug, Clone, Default)]
struct TrafficPublication {
    employment: BTreeMap<CellId, Employment>,
    job_assignments: BTreeMap<CellId, u64>,
    segment_flows: BTreeMap<SegmentId, u64>,
}

#[derive(Debug, Clone)]
struct ComponentCalculation {
    road_revision: u64,
    component_generation: u64,
    homes: Vec<Home>,
    jobs: Vec<Job>,
    jobs_by_endpoint: BTreeMap<NodeId, Vec<JobEndpoint>>,
    job_remaining: BTreeMap<CellId, u64>,
    remaining_job_capacity: u64,
    search_caches: BTreeMap<AccessKey, SearchCache>,
    next_home: usize,
    publication: TrafficPublication,
}

impl ComponentCalculation {
    fn new(
        road_revision: u64,
        component_generation: u64,
        graph: &RoadComponent,
        cells: &BTreeSet<CellId>,
        buildings: &BuildingState,
        cell_access: &BTreeMap<CellId, RoadAccess>,
    ) -> Self {
        let mut homes = Vec::new();
        let mut jobs = Vec::new();

        for cell in cells {
            let Some(building) = buildings.building(*cell) else {
                continue;
            };
            if building.stage() != BuildingStage::Occupied || building.capacity() == 0 {
                continue;
            }
            let Some(access) = cell_access.get(cell).copied() else {
                continue;
            };
            match building.definition().category {
                ZoneCategory::Residential => homes.push(Home {
                    cell: *cell,
                    workers: building.capacity(),
                    access,
                }),
                ZoneCategory::Commercial | ZoneCategory::Industrial => jobs.push(Job {
                    cell: *cell,
                    capacity: building.capacity(),
                    access,
                }),
            }
        }

        homes.sort_by_key(|home| home.cell);
        jobs.sort_by_key(|job| job.cell);

        let mut jobs_by_endpoint = BTreeMap::<NodeId, Vec<JobEndpoint>>::new();
        let mut job_remaining = BTreeMap::new();
        let mut remaining_job_capacity = 0_u64;
        for job in &jobs {
            jobs_by_endpoint
                .entry(job.access.start_node)
                .or_default()
                .push(JobEndpoint {
                    cell: job.cell,
                    access: job.access,
                    at_start: true,
                });
            jobs_by_endpoint
                .entry(job.access.end_node)
                .or_default()
                .push(JobEndpoint {
                    cell: job.cell,
                    access: job.access,
                    at_start: false,
                });
            job_remaining.insert(job.cell, job.capacity);
            remaining_job_capacity = remaining_job_capacity.saturating_add(job.capacity);
        }
        for endpoints in jobs_by_endpoint.values_mut() {
            endpoints.sort_by_key(|endpoint| endpoint.cell);
        }

        let mut publication = TrafficPublication::default();
        for segment in &graph.segments {
            publication.segment_flows.insert(*segment, 0);
        }

        Self {
            road_revision,
            component_generation,
            homes,
            jobs,
            jobs_by_endpoint,
            job_remaining,
            remaining_job_capacity,
            search_caches: BTreeMap::new(),
            next_home: 0,
            publication,
        }
    }
}

#[derive(Debug, Clone)]
struct ComponentState {
    graph: RoadComponent,
    cells: BTreeSet<CellId>,
    generation: u64,
    pending: bool,
    dirty_again: bool,
    calculation: Option<ComponentCalculation>,
    published: Option<TrafficPublication>,
}

impl ComponentState {
    fn new(graph: RoadComponent, generation: u64) -> Self {
        Self {
            graph,
            cells: BTreeSet::new(),
            generation,
            pending: true,
            dirty_again: false,
            calculation: None,
            published: None,
        }
    }

    fn mark_dirty(&mut self) {
        if self.calculation.is_some() {
            self.dirty_again = true;
        } else {
            self.pending = true;
        }
    }
}

#[derive(Resource, Default)]
pub struct TrafficState {
    topology: Option<TrafficTopology>,
    components: BTreeMap<NodeId, ComponentState>,
    cell_components: BTreeMap<CellId, NodeId>,
    cell_access: BTreeMap<CellId, RoadAccess>,
    segment_classes: BTreeMap<SegmentId, TrafficClass>,
    segment_flows: BTreeMap<SegmentId, u64>,
    job_assignments: BTreeMap<CellId, u64>,
    totals: TrafficTotals,
    generation: u64,
}

impl TrafficState {
    pub fn employment(&self, cell: CellId) -> Option<Employment> {
        self.components
            .values()
            .filter_map(|component| component.published.as_ref())
            .find_map(|publication| publication.employment.get(&cell).copied())
    }

    pub fn segment_class(&self, segment: SegmentId) -> Option<TrafficClass> {
        self.segment_classes.get(&segment).copied()
    }

    pub fn segment_classes(&self) -> &BTreeMap<SegmentId, TrafficClass> {
        &self.segment_classes
    }

    pub fn segment_flow(&self, segment: SegmentId) -> Option<u64> {
        self.segment_flows.get(&segment).copied()
    }

    pub fn assigned_workers_for_job(&self, cell: CellId) -> u64 {
        self.job_assignments.get(&cell).copied().unwrap_or(0)
    }

    pub const fn totals(&self) -> TrafficTotals {
        self.totals
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub fn pending_components(&self) -> usize {
        self.components
            .values()
            .filter(|component| component.pending || component.calculation.is_some())
            .count()
    }

    fn refresh_publication_indexes(&mut self) {
        self.segment_classes.clear();
        self.segment_flows.clear();
        self.job_assignments.clear();
        self.totals = TrafficTotals::default();

        for component in self.components.values() {
            let Some(publication) = &component.published else {
                continue;
            };
            for employment in publication.employment.values() {
                self.totals.workers = self
                    .totals
                    .workers
                    .saturating_add(employment.employed)
                    .saturating_add(employment.unemployed);
                self.totals.employed = self.totals.employed.saturating_add(employment.employed);
                self.totals.unemployed =
                    self.totals.unemployed.saturating_add(employment.unemployed);
            }
            for (job, workers) in &publication.job_assignments {
                self.job_assignments.insert(*job, *workers);
            }
            for (segment, flow) in &publication.segment_flows {
                self.segment_flows.insert(*segment, *flow);
                self.segment_classes
                    .insert(*segment, classify_traffic(*flow));
            }
        }
    }
}

pub(super) struct TrafficPlugin;

impl Plugin for TrafficPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TrafficState>()
            .add_systems(
                FixedUpdate,
                sync_traffic_inputs
                    .after(crate::facility::apply_facility_commands)
                    .in_set(SimulationSet::ApplyCommands),
            )
            .add_systems(
                FixedUpdate,
                advance_traffic
                    .after(crate::building::advance_buildings)
                    .in_set(SimulationSet::Advance),
            );
    }
}

fn sync_traffic_inputs(
    roads: Res<RoadNetwork>,
    buildings: Res<BuildingState>,
    mut changed: MessageReader<CellChanged>,
    mut state: ResMut<TrafficState>,
) {
    let topology_changed = state
        .topology
        .as_ref()
        .is_none_or(|topology| topology.revision != roads.revision());

    if topology_changed {
        rebuild_traffic_topology(&roads, &buildings, &mut state);
    }

    for event in changed.read() {
        refresh_cell_membership(event.0, &roads, &buildings, &mut state);
    }

    if topology_changed {
        state.refresh_publication_indexes();
    }
}

fn rebuild_traffic_topology(
    roads: &RoadNetwork,
    buildings: &BuildingState,
    state: &mut TrafficState,
) {
    let next = build_topology(roads);
    let old_topology = state.topology.take();
    let old_components = std::mem::take(&mut state.components);
    let mut affected_old = BTreeSet::new();
    let mut affected_new = BTreeSet::new();

    if let Some(previous) = &old_topology {
        let changed_segments =
            changed_segment_ids(&previous.segment_snapshot, &next.segment_snapshot);
        for segment_id in &changed_segments {
            if let Some((start, end, _, _)) = previous.segment_snapshot.get(segment_id) {
                for node in [*start, *end] {
                    if let Some(root) = previous.node_components.get(&node) {
                        affected_old.insert(*root);
                    }
                }
            }
            if let Some((start, end, _, _)) = next.segment_snapshot.get(segment_id) {
                for node in [*start, *end] {
                    if let Some(root) = previous.node_components.get(&node) {
                        affected_old.insert(*root);
                    }
                    if let Some(root) = next.node_components.get(&node) {
                        affected_new.insert(*root);
                    }
                }
            }
        }
        if changed_segments.is_empty() {
            affected_new.extend(next.components.keys().copied());
        }
        for (node, old_root) in &previous.node_components {
            if affected_old.contains(old_root)
                && let Some(new_root) = next.node_components.get(node)
            {
                affected_new.insert(*new_root);
            }
        }
    } else {
        affected_new.extend(next.components.keys().copied());
    }

    let mut components = BTreeMap::new();
    for (root, graph) in &next.components {
        let was_present = old_components.contains_key(root);
        let affected = affected_new.contains(root) || !was_present;
        let mut component = if affected {
            let generation = old_components
                .get(root)
                .map_or(1, |old| old.generation.saturating_add(1));
            ComponentState::new(graph.clone(), generation)
        } else {
            let mut preserved = old_components
                .get(root)
                .cloned()
                .expect("unaffected component existed before the topology change");
            preserved.graph = graph.clone();
            if let Some(calculation) = preserved.calculation.as_mut() {
                calculation.road_revision = next.revision;
                for cache in calculation.search_caches.values_mut() {
                    cache.road_revision = next.revision;
                }
            }
            preserved
        };
        component.cells.clear();
        components.insert(*root, component);
    }

    state.components = components;
    state.cell_components.clear();
    state.cell_access.clear();
    state.topology = Some(next);

    for cell in buildings.buildings().keys().copied() {
        attach_cell_without_dirty(cell, roads, state);
    }
    state.generation = state.generation.saturating_add(1);
}

fn attach_cell_without_dirty(cell: CellId, roads: &RoadNetwork, state: &mut TrafficState) {
    let Some((access, root)) = state.topology.as_ref().and_then(|topology| {
        let access = road_access_with_index(cell, roads, &topology.access_index)?;
        let root = topology.node_components.get(&access.start_node).copied()?;
        Some((access, root))
    }) else {
        return;
    };

    state.cell_components.insert(cell, root);
    state.cell_access.insert(cell, access);
    if let Some(component) = state.components.get_mut(&root) {
        component.cells.insert(cell);
    }
}

fn refresh_cell_membership(
    cell: CellId,
    roads: &RoadNetwork,
    buildings: &BuildingState,
    state: &mut TrafficState,
) {
    let old_root = state.cell_components.remove(&cell);
    state.cell_access.remove(&cell);
    if let Some(root) = old_root
        && let Some(component) = state.components.get_mut(&root)
    {
        component.cells.remove(&cell);
        component.mark_dirty();
    }

    if buildings.building(cell).is_none() {
        return;
    }
    attach_cell_without_dirty(cell, roads, state);
    if let Some(new_root) = state.cell_components.get(&cell).copied()
        && let Some(component) = state.components.get_mut(&new_root)
    {
        component.mark_dirty();
    }
}

fn build_topology(roads: &RoadNetwork) -> TrafficTopology {
    let mut adjacency = roads
        .nodes()
        .map(|node| (node.id(), Vec::<Edge>::new()))
        .collect::<BTreeMap<_, _>>();
    let mut segment_snapshot = BTreeMap::new();

    for segment in roads.segments() {
        let start = roads
            .node(segment.start_node())
            .expect("road segment start node must exist")
            .position();
        let end = roads
            .node(segment.end_node())
            .expect("road segment end node must exist")
            .position();
        let length_mm = road_length_mm(start, end);
        adjacency
            .entry(segment.start_node())
            .or_default()
            .push(Edge {
                to: segment.end_node(),
                segment: segment.id(),
                length_mm,
            });
        adjacency.entry(segment.end_node()).or_default().push(Edge {
            to: segment.start_node(),
            segment: segment.id(),
            length_mm,
        });
        segment_snapshot.insert(
            segment.id(),
            (segment.start_node(), segment.end_node(), start, end),
        );
    }
    for edges in adjacency.values_mut() {
        edges.sort_by_key(|edge| (edge.segment, edge.to));
    }

    let mut node_components = BTreeMap::new();
    let mut components = BTreeMap::new();
    for node in roads.nodes() {
        if node_components.contains_key(&node.id()) {
            continue;
        }
        let root = node.id();
        let mut queue = VecDeque::from([root]);
        let mut nodes = BTreeSet::from([root]);
        node_components.insert(root, root);

        while let Some(current) = queue.pop_front() {
            for edge in adjacency.get(&current).into_iter().flatten() {
                if let std::collections::btree_map::Entry::Vacant(entry) =
                    node_components.entry(edge.to)
                {
                    entry.insert(root);
                    nodes.insert(edge.to);
                    queue.push_back(edge.to);
                }
            }
        }

        let component_adjacency = nodes
            .iter()
            .map(|node_id| {
                (
                    *node_id,
                    adjacency.get(node_id).cloned().unwrap_or_default(),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let segments = component_adjacency
            .values()
            .flat_map(|edges| edges.iter().map(|edge| edge.segment))
            .collect::<BTreeSet<_>>();
        components.insert(
            root,
            RoadComponent {
                adjacency: component_adjacency,
                segments,
            },
        );
    }

    TrafficTopology {
        revision: roads.revision(),
        node_components,
        segment_snapshot,
        access_index: build_road_access_index(roads),
        components,
    }
}

fn changed_segment_ids(
    previous: &BTreeMap<SegmentId, (NodeId, NodeId, crate::road::WorldPos, crate::road::WorldPos)>,
    current: &BTreeMap<SegmentId, (NodeId, NodeId, crate::road::WorldPos, crate::road::WorldPos)>,
) -> Vec<SegmentId> {
    previous
        .keys()
        .chain(current.keys())
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|segment| previous.get(segment) != current.get(segment))
        .collect()
}

fn road_length_mm(start: crate::road::WorldPos, end: crate::road::WorldPos) -> u64 {
    let dx = i128::from(end.x) - i128::from(start.x);
    let dz = i128::from(end.z) - i128::from(start.z);
    integer_sqrt(u64::try_from(dx * dx + dz * dz).expect("road segment length fits u64"))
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

fn start_calculation(
    graph: &RoadComponent,
    cells: &BTreeSet<CellId>,
    generation: u64,
    roads: &RoadNetwork,
    buildings: &BuildingState,
    cell_access: &BTreeMap<CellId, RoadAccess>,
) -> ComponentCalculation {
    ComponentCalculation::new(
        roads.revision(),
        generation,
        graph,
        cells,
        buildings,
        cell_access,
    )
}

fn advance_traffic(
    roads: Res<RoadNetwork>,
    buildings: Res<BuildingState>,
    mut state: ResMut<TrafficState>,
) {
    let roots = state.components.keys().copied().collect::<Vec<_>>();
    let mut homes_processed = 0_usize;
    let mut node_expansions = 0_usize;
    let mut publication_changed = false;

    'components: for root in roots {
        loop {
            let start = state.components.get(&root).and_then(|component| {
                (component.pending && component.calculation.is_none()).then(|| {
                    (
                        component.graph.clone(),
                        component.cells.clone(),
                        component.generation,
                    )
                })
            });
            if let Some((graph, cells, generation)) = start {
                let calculation = start_calculation(
                    &graph,
                    &cells,
                    generation,
                    &roads,
                    &buildings,
                    &state.cell_access,
                );
                if let Some(component) = state.components.get_mut(&root) {
                    component.pending = false;
                    component.calculation = Some(calculation);
                }
            }

            let Some(component) = state.components.get_mut(&root) else {
                break;
            };
            let Some(calculation) = component.calculation.as_mut() else {
                break;
            };

            if calculation.next_home >= calculation.homes.len() {
                let completed = component.calculation.take().expect("calculation completed");
                component.published = Some(completed.publication);
                publication_changed = true;
                if component.dirty_again {
                    component.dirty_again = false;
                    component.pending = true;
                }
                continue;
            }

            if homes_processed >= TRAFFIC_HOME_BUDGET_PER_TICK
                || node_expansions >= TRAFFIC_NODE_EXPANSION_BUDGET_PER_TICK
            {
                break 'components;
            }

            let home = calculation.homes[calculation.next_home].clone();
            if calculation.remaining_job_capacity == 0 {
                calculation.publication.employment.insert(
                    home.cell,
                    Employment {
                        employed: 0,
                        unemployed: home.workers,
                    },
                );
                calculation.next_home += 1;
                homes_processed += 1;
                continue;
            }

            let key = AccessKey::from(home.access);
            let road_revision = calculation.road_revision;
            let component_generation = calculation.component_generation;
            let jobs = &calculation.jobs;
            let graph = &component.graph;
            let cache = calculation.search_caches.entry(key).or_insert_with(|| {
                SearchCache::new(road_revision, component_generation, home.access, jobs)
            });
            debug_assert_eq!(cache.road_revision, calculation.road_revision);
            debug_assert_eq!(cache.component_generation, calculation.component_generation);

            let available_expansions =
                TRAFFIC_NODE_EXPANSION_BUDGET_PER_TICK.saturating_sub(node_expansions);
            let (ready, expansions) = cache.advance_until_ready(
                graph,
                &calculation.jobs_by_endpoint,
                &calculation.job_remaining,
                home.workers,
                available_expansions,
            );
            node_expansions = node_expansions.saturating_add(expansions);
            if !ready {
                break 'components;
            }

            cache.consume(
                &home,
                home.workers,
                &mut calculation.job_remaining,
                &mut calculation.remaining_job_capacity,
                &mut calculation.publication,
            );
            calculation.next_home += 1;
            homes_processed += 1;
        }
    }

    if publication_changed {
        state.generation = state.generation.saturating_add(1);
        state.refresh_publication_indexes();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::{
        AccessKey, ComponentCalculation, ComponentState, Edge, Home, Job, JobEndpoint,
        RoadComponent, SearchCache, TrafficClass, TrafficPublication, TrafficState,
        TrafficTopology, classify_traffic,
    };
    use crate::{
        SimulationPlugin,
        building::{BuildingStage, BuildingState, parse_catalog},
        facility::RoadAccess,
        road::{NodeId, RoadCommand, RoadCommandId, RoadNetwork, RoadTypeId, SegmentId, WorldPos},
        schedule::SimulationRunning,
        zoning::{CellId, ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity},
    };
    use bevy_app::{App, FixedUpdate};

    #[test]
    fn traffic_thresholds_match_the_published_capacity_contract() {
        assert_eq!(classify_traffic(0), TrafficClass::Free);
        assert_eq!(classify_traffic(99), TrafficClass::Free);
        assert_eq!(classify_traffic(100), TrafficClass::Busy);
        assert_eq!(classify_traffic(179), TrafficClass::Busy);
        assert_eq!(classify_traffic(180), TrafficClass::Congested);
        assert_eq!(classify_traffic(500), TrafficClass::Congested);
    }

    #[test]
    fn simulation_plugin_registers_traffic_state_without_rendering() {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        assert!(app.world().contains_resource::<super::TrafficState>());
    }

    fn employment_test_app() -> App {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        app.insert_resource(
            parse_catalog(include_str!("../../../../assets/buildings/catalog.ron"))
                .expect("the shipped building catalog is valid"),
        );
        app.world_mut()
            .write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(1),
                start: WorldPos::new(-40_000, 0, 0),
                end: WorldPos::new(40_000, 0, 0),
                road_type: RoadTypeId::new(1),
            })
            .expect("road command buffer is initialized");
        app.world_mut()
            .write_message(ZoneCommand::SetZone {
                id: ZoneCommandId::new(2),
                from: CellId::new(0, 2),
                to: CellId::new(0, 2),
                category: ZoneCategory::Residential,
                density: ZoneDensity::Low,
            })
            .expect("zone command buffer is initialized");
        for (id, cell) in [(3, CellId::new(-2, 2)), (4, CellId::new(2, 2))] {
            app.world_mut()
                .write_message(ZoneCommand::SetZone {
                    id: ZoneCommandId::new(id),
                    from: cell,
                    to: cell,
                    category: ZoneCategory::Commercial,
                    density: ZoneDensity::Low,
                })
                .expect("zone command buffer is initialized");
        }
        app
    }

    fn advance_ticks(app: &mut App, count: usize) {
        for _ in 0..count {
            app.world_mut().run_schedule(FixedUpdate);
        }
    }

    #[test]
    fn equal_distance_jobs_are_filled_by_cell_order_and_flow_is_published() {
        let mut app = employment_test_app();
        advance_ticks(&mut app, 52);

        let home = CellId::new(0, 2);
        let earlier_job = CellId::new(-2, 2);
        let later_job = CellId::new(2, 2);
        let buildings = app.world().resource::<BuildingState>();
        assert_eq!(
            buildings.building(home).map(|building| building.stage()),
            Some(BuildingStage::Occupied)
        );
        assert_eq!(
            buildings
                .building(earlier_job)
                .map(|building| building.stage()),
            Some(BuildingStage::Occupied)
        );
        assert_eq!(
            buildings
                .building(later_job)
                .map(|building| building.stage()),
            Some(BuildingStage::Occupied)
        );

        let traffic = app.world().resource::<TrafficState>();
        let employment = traffic
            .employment(home)
            .expect("occupied residential building receives a publication");
        assert_eq!(employment.employed, 20);
        assert_eq!(employment.unemployed, 0);
        assert_eq!(traffic.assigned_workers_for_job(earlier_job), 20);
        assert_eq!(traffic.assigned_workers_for_job(later_job), 0);
        assert_eq!(traffic.totals().workers, 20);
        assert_eq!(traffic.totals().employed, 20);
        assert_eq!(traffic.totals().unemployed, 0);

        let roads = app.world().resource::<RoadNetwork>();
        let segment = roads
            .segments()
            .next()
            .expect("the test road is one straight segment")
            .id();
        assert_eq!(traffic.segment_flow(segment), Some(20));

        // Independent oracle for this one-edge topology: both job cells are 16 m
        // from the home attachment, and the lower CellId wins the equal-distance tie.
        let expected_distance_mm = 16_000_u64;
        assert_eq!(earlier_job.x.abs_diff(home.x) * 8_000, expected_distance_mm);
    }

    #[test]
    fn pause_keeps_pending_traffic_unpublished_until_advance_resumes() {
        let mut app = employment_test_app();
        advance_ticks(&mut app, 51);
        app.world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(false);
        app.world_mut().run_schedule(FixedUpdate);

        let home = CellId::new(0, 2);
        assert_eq!(
            app.world().resource::<TrafficState>().employment(home),
            None
        );
        assert!(app.world().resource::<TrafficState>().pending_components() > 0);

        app.world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(true);
        app.world_mut().run_schedule(FixedUpdate);
        assert_eq!(
            app.world()
                .resource::<TrafficState>()
                .employment(home)
                .map(|result| result.employed),
            Some(20)
        );
    }

    #[test]
    fn no_job_capacity_marks_workers_unemployed_without_route_expansion() {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        app.insert_resource(
            parse_catalog(include_str!("../../../../assets/buildings/catalog.ron"))
                .expect("the shipped building catalog is valid"),
        );
        app.world_mut()
            .write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(1),
                start: WorldPos::new(-40_000, 0, 0),
                end: WorldPos::new(40_000, 0, 0),
                road_type: RoadTypeId::new(1),
            })
            .expect("road command buffer is initialized");
        app.world_mut()
            .write_message(ZoneCommand::SetZone {
                id: ZoneCommandId::new(2),
                from: CellId::new(0, 2),
                to: CellId::new(0, 2),
                category: ZoneCategory::Residential,
                density: ZoneDensity::Low,
            })
            .expect("zone command buffer is initialized");

        advance_ticks(&mut app, 52);
        let employment = app
            .world()
            .resource::<TrafficState>()
            .employment(CellId::new(0, 2))
            .expect("residential worker record is published");
        assert_eq!(employment.employed, 0);
        assert_eq!(employment.unemployed, 20);
    }
    #[test]
    fn equal_cost_routes_choose_the_smallest_segment_id_sequence() {
        let node = |id| NodeId::for_test(id);
        let segment = |id| SegmentId::for_test(id);
        let mut graph = RoadComponent::default();
        for (from, to, segment_id, length_mm) in [
            (1, 2, 20, 100),
            (2, 4, 21, 100),
            (1, 3, 10, 100),
            (3, 4, 11, 100),
            (4, 5, 30, 10),
        ] {
            graph.adjacency.entry(node(from)).or_default().push(Edge {
                to: node(to),
                segment: segment(segment_id),
                length_mm,
            });
            graph.adjacency.entry(node(to)).or_default().push(Edge {
                to: node(from),
                segment: segment(segment_id),
                length_mm,
            });
            graph.segments.insert(segment(segment_id));
        }
        for edges in graph.adjacency.values_mut() {
            edges.sort_by_key(|edge| (edge.segment, edge.to));
        }

        let source = RoadAccess {
            segment_id: segment(1),
            start_node: node(1),
            end_node: node(6),
            length_mm: 10,
            offset_mm: 0,
        };
        let job_cell = CellId::new(4, 4);
        let job_access = RoadAccess {
            segment_id: segment(30),
            start_node: node(4),
            end_node: node(5),
            length_mm: 10,
            offset_mm: 0,
        };
        let jobs = vec![Job {
            cell: job_cell,
            capacity: 10,
            access: job_access,
        }];
        let endpoints = BTreeMap::from([(
            node(4),
            vec![JobEndpoint {
                cell: job_cell,
                access: job_access,
                at_start: true,
            }],
        )]);
        let remaining_jobs = BTreeMap::from([(job_cell, 10)]);
        let mut cache = SearchCache::new(0, 1, source, &jobs);

        let (ready, expansions) =
            cache.advance_until_ready(&graph, &endpoints, &remaining_jobs, 10, 32);
        assert!(ready);
        assert!(expansions <= 32);
        let candidate = cache
            .candidates
            .values()
            .next()
            .expect("the job endpoint is reachable");
        assert_eq!(
            cache.route_for_candidate(candidate),
            Some(vec![segment(10), segment(11)])
        );
    }

    fn pending_unemployed_component(root_id: u64, first_cell_x: i64) -> ComponentState {
        let access = RoadAccess {
            segment_id: SegmentId::for_test(root_id),
            start_node: NodeId::for_test(root_id),
            end_node: NodeId::for_test(root_id + 1),
            length_mm: 10,
            offset_mm: 0,
        };
        let homes = (0..40)
            .map(|index| Home {
                cell: CellId::new(first_cell_x + index, 0),
                workers: 20,
                access,
            })
            .collect();
        ComponentState {
            graph: RoadComponent::default(),
            cells: BTreeSet::new(),
            generation: 1,
            pending: false,
            dirty_again: false,
            calculation: Some(ComponentCalculation {
                road_revision: 0,
                component_generation: 1,
                homes,
                jobs: Vec::new(),
                jobs_by_endpoint: BTreeMap::new(),
                job_remaining: BTreeMap::new(),
                remaining_job_capacity: 0,
                search_caches: BTreeMap::<AccessKey, SearchCache>::new(),
                next_home: 0,
                publication: TrafficPublication::default(),
            }),
            published: Some(TrafficPublication::default()),
        }
    }

    #[test]
    fn home_budget_is_64_across_component_boundaries() {
        let mut state = TrafficState::default();
        state.components.insert(
            NodeId::for_test(1),
            pending_unemployed_component(1, 0),
        );
        state.components.insert(
            NodeId::for_test(2),
            pending_unemployed_component(2, 100),
        );
        state.topology = Some(TrafficTopology {
            revision: 0,
            node_components: BTreeMap::new(),
            segment_snapshot: BTreeMap::new(),
            access_index: super::RoadAccessIndex::default(),
            components: BTreeMap::new(),
        });

        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        app.insert_resource(state);

        app.world_mut().run_schedule(FixedUpdate);
        let traffic = app.world().resource::<TrafficState>();
        assert_eq!(traffic.pending_components(), 1);
        assert_eq!(traffic.totals().workers, 40 * 20);
        assert_eq!(traffic.totals().unemployed, 40 * 20);

        app.world_mut().run_schedule(FixedUpdate);
        let traffic = app.world().resource::<TrafficState>();
        assert_eq!(traffic.pending_components(), 0);
        assert_eq!(traffic.totals().workers, 80 * 20);
        assert_eq!(traffic.totals().unemployed, 80 * 20);
    }

}
