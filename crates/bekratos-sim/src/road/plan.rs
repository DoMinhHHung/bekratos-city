//! Read-only road planning and atomic application of validated plans.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use bevy_ecs::prelude::{MessageReader, MessageWriter, ResMut};

use super::geometry::{
    compare_nonnegative_rationals, expanded_bounds_intersect, orthogonal_projection,
    point_on_segment, point_within_segment_radius, positive_collinear_overlap,
    quantize_rational_point, segment_intersection, segments_intersect, squared_distance,
};
use super::messages::{RoadCommand, RoadCommandResult, RoadError, RoadOutcome};
use super::network::RoadNetwork;
use super::types::{
    NodeId, ROAD_MAX_SPLITS_PER_COMMAND, ROAD_MIN_SEGMENT_LENGTH_MM, ROAD_SNAP_DISTANCE_MM,
    ROAD_WORLD_BOUND_MM, RoadGeometry, RoadNode, RoadSegment, RoadTypeId, SegmentId, WorldPos,
};

/// A validated description of one atomic network transition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoadPlan {
    base_revision: u64,
    next_revision: u64,
    node_upserts: Vec<RoadNode>,
    segment_upserts: Vec<RoadSegment>,
    removed_segments: Vec<SegmentId>,
    removed_nodes: Vec<NodeId>,
    next_node_id: u64,
    next_segment_id: u64,
    outcome: RoadOutcome,
}

#[derive(Debug, Clone, Copy)]
struct ResolvedEndpoint {
    position: WorldPos,
    node_id: Option<NodeId>,
    body_segment_id: Option<SegmentId>,
}

#[derive(Debug, Clone, Default)]
struct SplitPoint {
    position: WorldPos,
    existing_node: Option<NodeId>,
    segments: BTreeSet<SegmentId>,
    split_new_road: bool,
}

impl RoadNetwork {
    /// Validates a command against an immutable network snapshot and returns a commit-ready plan.
    ///
    /// This method does not mutate topology, allocators, or revision.
    pub fn plan(&self, command: RoadCommand) -> Result<RoadPlan, RoadError> {
        match command {
            RoadCommand::BuildStraight {
                start,
                end,
                road_type,
                ..
            } => self.plan_build_straight(start, end, road_type),
            RoadCommand::RemoveSegment { segment_id, .. } => self.plan_remove_segment(segment_id),
        }
    }

    /// Applies a previously validated plan. The revision check is the only fallible operation.
    ///
    /// This is crate-private so callers outside bekratos-sim cannot mutate RoadNetwork through
    /// ResMut. Every geometry decision and all allocations are completed by plan().
    pub(crate) fn apply(&mut self, plan: RoadPlan) -> Result<RoadOutcome, RoadError> {
        if plan.base_revision != self.revision {
            return Err(RoadError::StalePlan);
        }

        for segment_id in plan.removed_segments {
            self.segments.remove(&segment_id);
        }
        for node_id in plan.removed_nodes {
            self.nodes.remove(&node_id);
        }
        for node in plan.node_upserts {
            self.nodes.insert(node.id(), node);
        }
        for segment in plan.segment_upserts {
            self.segments.insert(segment.id(), segment);
        }

        self.next_node_id = plan.next_node_id;
        self.next_segment_id = plan.next_segment_id;
        self.revision = plan.next_revision;

        Ok(plan.outcome)
    }

    fn plan_build_straight(
        &self,
        start_input: WorldPos,
        end_input: WorldPos,
        road_type: RoadTypeId,
    ) -> Result<RoadPlan, RoadError> {
        validate_input_position(start_input)?;
        validate_input_position(end_input)?;

        let start = self.resolve_endpoint(start_input)?;
        let end = self.resolve_endpoint(end_input)?;

        if start.node_id.is_some() && start.node_id == end.node_id {
            return Err(RoadError::TooShort);
        }
        let minimum_length_squared = i128::from(ROAD_MIN_SEGMENT_LENGTH_MM).pow(2);
        if squared_distance(start_input, end_input) < minimum_length_squared
            || squared_distance(start.position, end.position) < minimum_length_squared
        {
            return Err(RoadError::TooShort);
        }

        let candidates = self.candidate_segments(start.position, end.position);
        if start.body_segment_id.is_some() && start.body_segment_id == end.body_segment_id {
            return Err(RoadError::Overlapping);
        }

        for &segment in &candidates {
            let (old_start, old_end) = self.segment_positions(segment);
            if positive_collinear_overlap(start.position, end.position, old_start, old_end)
                || (point_on_segment(start.position, old_start, old_end)
                    && point_on_segment(end.position, old_start, old_end))
            {
                return Err(RoadError::Overlapping);
            }
        }

        let mut split_points = BTreeMap::new();
        for endpoint in [start, end] {
            if let Some(segment_id) = endpoint.body_segment_id {
                register_split_point(
                    &mut split_points,
                    endpoint.position,
                    Some(segment_id),
                    false,
                    endpoint.node_id,
                )?;
            }
        }

        for node in self.candidate_nodes(start.position, end.position, ROAD_SNAP_DISTANCE_MM) {
            if start.node_id == Some(node.id()) || end.node_id == Some(node.id()) {
                continue;
            }
            if node.position() != start.position
                && node.position() != end.position
                && point_on_segment(node.position(), start.position, end.position)
            {
                register_split_point(
                    &mut split_points,
                    node.position(),
                    None,
                    true,
                    Some(node.id()),
                )?;
            }
        }

        let endpoint_body_segments = [start.body_segment_id, end.body_segment_id]
            .into_iter()
            .flatten()
            .collect::<BTreeSet<_>>();
        for &segment in &candidates {
            if endpoint_body_segments.contains(&segment.id()) {
                continue;
            }

            let (old_start, old_end) = self.segment_positions(segment);
            let Some(intersection) =
                segment_intersection(start.position, end.position, old_start, old_end)
            else {
                continue;
            };

            let first_is_interior = intersection.first_parameter_numerator > 0
                && intersection.first_parameter_numerator
                    < intersection.first_parameter_denominator;
            let second_is_interior = intersection.second_parameter_numerator > 0
                && intersection.second_parameter_numerator
                    < intersection.second_parameter_denominator;

            if !second_is_interior {
                continue;
            }

            let position = quantize_rational_point(intersection.point)
                .ok_or(RoadError::InvalidIntersection)?;
            register_split_point(
                &mut split_points,
                position,
                Some(segment.id()),
                first_is_interior,
                None,
            )?;
        }

        if split_points.len() > ROAD_MAX_SPLITS_PER_COMMAND {
            return Err(RoadError::TooManySplits);
        }

        let road_split_positions = sort_positions_along(
            start.position,
            end.position,
            split_points
                .values()
                .filter(|point| point.split_new_road)
                .map(|point| point.position)
                .filter(|position| *position != start.position && *position != end.position)
                .collect(),
        );
        let mut road_chain = Vec::with_capacity(road_split_positions.len() + 2);
        road_chain.push(start.position);
        road_chain.extend(road_split_positions.iter().copied());
        road_chain.push(end.position);
        validate_minimum_piece_lengths(&road_chain)?;

        let mut split_positions_by_segment = BTreeMap::<SegmentId, Vec<WorldPos>>::new();
        for point in split_points.values() {
            for segment_id in &point.segments {
                let segment = self.segment(*segment_id).ok_or(RoadError::InvalidIntersection)?;
                let (old_start, old_end) = self.segment_positions(segment);
                if point.position != old_start && point.position != old_end {
                    split_positions_by_segment
                        .entry(*segment_id)
                        .or_default()
                        .push(point.position);
                }
            }
        }

        for (segment_id, positions) in &mut split_positions_by_segment {
            let segment = self.segment(*segment_id).ok_or(RoadError::InvalidIntersection)?;
            let (old_start, old_end) = self.segment_positions(segment);
            *positions = sort_positions_along(old_start, old_end, std::mem::take(positions));

            let mut chain = Vec::with_capacity(positions.len() + 2);
            chain.push(old_start);
            chain.extend(positions.iter().copied());
            chain.push(old_end);
            validate_minimum_piece_lengths(&chain)?;
        }

        let mut next_node_id = self.next_node_id;
        let mut node_ids_by_position = self
            .nodes()
            .map(|node| (coordinate_key(node.position()), node.id()))
            .collect::<BTreeMap<_, _>>();
        let mut new_nodes = BTreeMap::new();
        let mut created_nodes = Vec::new();

        let start_node = ensure_node_id(
            start.position,
            start.node_id,
            &mut node_ids_by_position,
            &mut new_nodes,
            &mut created_nodes,
            &mut next_node_id,
        )?;
        let end_node = ensure_node_id(
            end.position,
            end.node_id,
            &mut node_ids_by_position,
            &mut new_nodes,
            &mut created_nodes,
            &mut next_node_id,
        )?;

        let mut road_split_nodes = Vec::with_capacity(road_split_positions.len());
        for position in &road_split_positions {
            let existing_node = split_points
                .get(&coordinate_key(*position))
                .and_then(|point| point.existing_node);
            let node_id = ensure_node_id(
                *position,
                existing_node,
                &mut node_ids_by_position,
                &mut new_nodes,
                &mut created_nodes,
                &mut next_node_id,
            )?;
            road_split_nodes.push(node_id);
        }

        let mut segment_upserts = BTreeMap::<SegmentId, RoadSegment>::new();
        let mut created_segments = Vec::new();
        let mut updated_segments = Vec::new();
        let mut old_split_segments = Vec::new();
        let mut next_segment_id = self.next_segment_id;

        for (segment_id, positions) in &split_positions_by_segment {
            let original = self.segment(*segment_id).ok_or(RoadError::InvalidIntersection)?;
            let mut node_sequence = Vec::with_capacity(positions.len() + 2);
            node_sequence.push(original.start_node());
            for position in positions {
                let node_id = *node_ids_by_position
                    .get(&coordinate_key(*position))
                    .ok_or(RoadError::InvalidIntersection)?;
                node_sequence.push(node_id);
            }
            node_sequence.push(original.end_node());

            let mut piece_ids = Vec::with_capacity(node_sequence.len() - 1);
            for piece_index in 0..node_sequence.len() - 1 {
                let piece_id = if piece_index == 0 {
                    *segment_id
                } else {
                    let id = allocate_segment_id(&mut next_segment_id)?;
                    created_segments.push(id);
                    id
                };
                piece_ids.push(piece_id);
                segment_upserts.insert(
                    piece_id,
                    RoadSegment::new(
                        piece_id,
                        node_sequence[piece_index],
                        node_sequence[piece_index + 1],
                        original.road_type(),
                        original.geometry(),
                    ),
                );
            }
            updated_segments.push(*segment_id);
            old_split_segments.push((*segment_id, original.end_node(), piece_ids));
        }

        let mut road_node_sequence = Vec::with_capacity(road_split_nodes.len() + 2);
        road_node_sequence.push(start_node);
        road_node_sequence.extend(road_split_nodes);
        road_node_sequence.push(end_node);

        let mut new_road_segment_ids = Vec::with_capacity(road_node_sequence.len() - 1);
        for piece_index in 0..road_node_sequence.len() - 1 {
            let segment_id = allocate_segment_id(&mut next_segment_id)?;
            segment_upserts.insert(
                segment_id,
                RoadSegment::new(
                    segment_id,
                    road_node_sequence[piece_index],
                    road_node_sequence[piece_index + 1],
                    road_type,
                    RoadGeometry::Straight,
                ),
            );
            new_road_segment_ids.push(segment_id);
            created_segments.push(segment_id);
        }

        let mut touched_nodes = new_nodes;
        for (original_segment_id, old_end_node, _) in &old_split_segments {
            let node = touch_node(self, &mut touched_nodes, *old_end_node);
            node.disconnect_segment(*original_segment_id);
        }
        for segment in segment_upserts.values() {
            touch_node(self, &mut touched_nodes, segment.start_node())
                .connect_segment(segment.id());
            touch_node(self, &mut touched_nodes, segment.end_node())
                .connect_segment(segment.id());
        }

        let final_nodes = self
            .nodes
            .iter()
            .map(|(node_id, node)| (*node_id, node.clone()))
            .chain(touched_nodes.iter().map(|(node_id, node)| (*node_id, node.clone())))
            .collect::<BTreeMap<_, _>>();
        let final_segments = self
            .segments
            .iter()
            .map(|(segment_id, segment)| (*segment_id, segment.clone()))
            .chain(segment_upserts.iter().map(|(segment_id, segment)| (*segment_id, segment.clone())))
            .collect::<BTreeMap<_, _>>();
        let changed_segment_ids = segment_upserts.keys().copied().collect::<BTreeSet<_>>();
        validate_final_topology(
            &final_nodes,
            &final_segments,
            &changed_segment_ids,
            &created_nodes,
        )?;

        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(RoadError::InvalidIntersection)?;

        Ok(RoadPlan {
            base_revision: self.revision,
            next_revision,
            node_upserts: touched_nodes.into_values().collect(),
            segment_upserts: segment_upserts.into_values().collect(),
            removed_segments: Vec::new(),
            removed_nodes: Vec::new(),
            next_node_id,
            next_segment_id,
            outcome: RoadOutcome {
                created_nodes,
                created_segments,
                updated_segments,
                ..RoadOutcome::default()
            },
        })
    }

    fn plan_remove_segment(&self, segment_id: SegmentId) -> Result<RoadPlan, RoadError> {
        let segment = self.segment(segment_id).ok_or(RoadError::SegmentNotFound)?;
        let start_node_id = segment.start_node();
        let end_node_id = segment.end_node();

        let mut touched_nodes = BTreeMap::new();
        for node_id in [start_node_id, end_node_id] {
            let mut node = self
                .node(node_id)
                .expect("segment endpoint must exist")
                .clone();
            node.disconnect_segment(segment_id);
            touched_nodes.insert(node_id, node);
        }

        let removed_nodes = touched_nodes
            .iter()
            .filter(|(_, node)| node.incident_segments().is_empty())
            .map(|(node_id, _)| *node_id)
            .collect::<Vec<_>>();
        for node_id in &removed_nodes {
            touched_nodes.remove(node_id);
        }

        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(RoadError::InvalidIntersection)?;

        Ok(RoadPlan {
            base_revision: self.revision,
            next_revision,
            node_upserts: touched_nodes.into_values().collect(),
            segment_upserts: Vec::new(),
            removed_segments: vec![segment_id],
            removed_nodes: removed_nodes.clone(),
            next_node_id: self.next_node_id,
            next_segment_id: self.next_segment_id,
            outcome: RoadOutcome {
                removed_segments: vec![segment_id],
                removed_nodes,
                ..RoadOutcome::default()
            },
        })
    }

    fn resolve_endpoint(&self, position: WorldPos) -> Result<ResolvedEndpoint, RoadError> {
        let snap_squared = i128::from(ROAD_SNAP_DISTANCE_MM).pow(2);
        let nearest_node = self
            .candidate_nodes(position, position, ROAD_SNAP_DISTANCE_MM)
            .into_iter()
            .map(|node| (squared_distance(position, node.position()), node))
            .filter(|(distance, _)| *distance <= snap_squared)
            .min_by_key(|(distance, node)| (*distance, node.id()));

        if let Some((_, node)) = nearest_node {
            return Ok(ResolvedEndpoint {
                position: node.position(),
                node_id: Some(node.id()),
                body_segment_id: None,
            });
        }

        let mut nearest_projection = None;
        for segment in self.candidate_segments(position, position) {
            let (segment_start, segment_end) = self.segment_positions(segment);
            let Some(projection) = orthogonal_projection(position, segment_start, segment_end) else {
                continue;
            };
            if compare_nonnegative_rationals(
                projection.distance_numerator,
                projection.distance_denominator,
                snap_squared,
                1,
            ) == Ordering::Greater
            {
                continue;
            }

            let replace = nearest_projection.is_none_or(|(best_segment, best_projection): (
                &RoadSegment,
                super::geometry::SegmentProjection,
            )| {
                match compare_nonnegative_rationals(
                    projection.distance_numerator,
                    projection.distance_denominator,
                    best_projection.distance_numerator,
                    best_projection.distance_denominator,
                ) {
                    Ordering::Less => true,
                    Ordering::Equal => segment.id() < best_segment.id(),
                    Ordering::Greater => false,
                }
            });
            if replace {
                nearest_projection = Some((segment, projection));
            }
        }

        if let Some((segment, projection)) = nearest_projection {
            let snapped_position = quantize_rational_point(projection.point)
                .ok_or(RoadError::InvalidIntersection)?;
            let node_id = self
                .nodes()
                .find(|node| node.position() == snapped_position)
                .map(RoadNode::id);
            return Ok(ResolvedEndpoint {
                position: snapped_position,
                node_id,
                body_segment_id: Some(segment.id()),
            });
        }

        Ok(ResolvedEndpoint {
            position,
            node_id: None,
            body_segment_id: None,
        })
    }

    /// Collects every node that can be relevant to snap, pass-through, or clearance queries.
    /// The expanded axis-aligned bounds are a safe early filter for the exact 4 m tests.
    fn candidate_nodes(&self, start: WorldPos, end: WorldPos, padding_mm: i64) -> Vec<&RoadNode> {
        let padding = i128::from(padding_mm);
        let min_x = i128::from(start.x.min(end.x)) - padding;
        let max_x = i128::from(start.x.max(end.x)) + padding;
        let min_z = i128::from(start.z.min(end.z)) - padding;
        let max_z = i128::from(start.z.max(end.z)) + padding;

        self.nodes()
            .filter(|node| {
                let position = node.position();
                (min_x..=max_x).contains(&i128::from(position.x))
                    && (min_z..=max_z).contains(&i128::from(position.z))
            })
            .collect()
    }

    fn candidate_segments(&self, start: WorldPos, end: WorldPos) -> Vec<&RoadSegment> {
        self.segments()
            .filter(|segment| {
                let (old_start, old_end) = self.segment_positions(segment);
                expanded_bounds_intersect(start, end, old_start, old_end, ROAD_SNAP_DISTANCE_MM)
            })
            .collect()
    }

    fn segment_positions(&self, segment: &RoadSegment) -> (WorldPos, WorldPos) {
        let start = self
            .node(segment.start_node())
            .expect("segment start node must exist")
            .position();
        let end = self
            .node(segment.end_node())
            .expect("segment end node must exist")
            .position();
        (start, end)
    }


fn shares_endpoint_node(
    start: ResolvedEndpoint,
    end: ResolvedEndpoint,
    segment: &RoadSegment,
    old_start: WorldPos,
    old_end: WorldPos,
) -> bool {
    (start.node_id == Some(segment.start_node()) && start.position == old_start)
        || (start.node_id == Some(segment.end_node()) && start.position == old_end)
        || (end.node_id == Some(segment.start_node()) && end.position == old_start)
        || (end.node_id == Some(segment.end_node()) && end.position == old_end)
}

fn validate_input_position(position: WorldPos) -> Result<(), RoadError> {
    let bound = ROAD_WORLD_BOUND_MM;
    if position.y != 0
        || !(-bound..=bound).contains(&position.x)
        || !(-bound..=bound).contains(&position.z)
    {
        return Err(RoadError::OutOfBounds);
    }
    Ok(())
}


fn coordinate_key(position: WorldPos) -> (i64, i64) {
    (position.x, position.z)
}

fn register_split_point(
    split_points: &mut BTreeMap<(i64, i64), SplitPoint>,
    position: WorldPos,
    segment_id: Option<SegmentId>,
    split_new_road: bool,
    existing_node: Option<NodeId>,
) -> Result<(), RoadError> {
    let point = split_points
        .entry(coordinate_key(position))
        .or_insert_with(|| SplitPoint {
            position,
            existing_node,
            segments: BTreeSet::new(),
            split_new_road: false,
        });
    if let (Some(existing), Some(candidate)) = (point.existing_node, existing_node) {
        if existing != candidate {
            return Err(RoadError::InvalidIntersection);
        }
    }
    if point.existing_node.is_none() {
        point.existing_node = existing_node;
    }
    if let Some(segment_id) = segment_id {
        point.segments.insert(segment_id);
    }
    point.split_new_road |= split_new_road;
    Ok(())
}

fn sort_positions_along(start: WorldPos, end: WorldPos, mut positions: Vec<WorldPos>) -> Vec<WorldPos> {
    let dx = i128::from(end.x) - i128::from(start.x);
    let dz = i128::from(end.z) - i128::from(start.z);
    positions.sort_by(|left, right| {
        let left_parameter = (i128::from(left.x) - i128::from(start.x)) * dx
            + (i128::from(left.z) - i128::from(start.z)) * dz;
        let right_parameter = (i128::from(right.x) - i128::from(start.x)) * dx
            + (i128::from(right.z) - i128::from(start.z)) * dz;
        left_parameter
            .cmp(&right_parameter)
            .then_with(|| (left.x, left.z).cmp(&(right.x, right.z)))
    });
    positions.dedup_by_key(|position| coordinate_key(*position));
    positions
}

fn validate_minimum_piece_lengths(points: &[WorldPos]) -> Result<(), RoadError> {
    let minimum_squared = i128::from(ROAD_MIN_SEGMENT_LENGTH_MM).pow(2);
    for pair in points.windows(2) {
        if squared_distance(pair[0], pair[1]) < minimum_squared {
            return Err(RoadError::TooShort);
        }
    }
    Ok(())
}

fn ensure_node_id(
    position: WorldPos,
    preferred_node: Option<NodeId>,
    node_ids_by_position: &mut BTreeMap<(i64, i64), NodeId>,
    new_nodes: &mut BTreeMap<NodeId, RoadNode>,
    created_nodes: &mut Vec<NodeId>,
    next_node_id: &mut u64,
) -> Result<NodeId, RoadError> {
    let key = coordinate_key(position);
    if let Some(node_id) = preferred_node {
        if let Some(existing) = node_ids_by_position.get(&key) {
            if *existing != node_id {
                return Err(RoadError::InvalidIntersection);
            }
        } else {
            node_ids_by_position.insert(key, node_id);
        }
        return Ok(node_id);
    }
    if let Some(node_id) = node_ids_by_position.get(&key) {
        return Ok(*node_id);
    }

    let node_id = allocate_node_id(next_node_id)?;
    node_ids_by_position.insert(key, node_id);
    new_nodes.insert(node_id, RoadNode::new(node_id, position));
    created_nodes.push(node_id);
    Ok(node_id)
}

fn touch_node<'a>(
    network: &RoadNetwork,
    touched_nodes: &'a mut BTreeMap<NodeId, RoadNode>,
    node_id: NodeId,
) -> &'a mut RoadNode {
    touched_nodes.entry(node_id).or_insert_with(|| {
        network
            .node(node_id)
            .expect("road segment endpoint or split node must exist")
            .clone()
    })
}

fn candidate_nodes_in(
    nodes: &BTreeMap<NodeId, RoadNode>,
    start: WorldPos,
    end: WorldPos,
    padding_mm: i64,
) -> Vec<&RoadNode> {
    let padding = i128::from(padding_mm);
    let min_x = i128::from(start.x.min(end.x)) - padding;
    let max_x = i128::from(start.x.max(end.x)) + padding;
    let min_z = i128::from(start.z.min(end.z)) - padding;
    let max_z = i128::from(start.z.max(end.z)) + padding;

    nodes
        .values()
        .filter(|node| {
            let position = node.position();
            (min_x..=max_x).contains(&i128::from(position.x))
                && (min_z..=max_z).contains(&i128::from(position.z))
        })
        .collect()
}

fn candidate_segments_in<'a>(
    nodes: &BTreeMap<NodeId, RoadNode>,
    segments: &'a BTreeMap<SegmentId, RoadSegment>,
    start: WorldPos,
    end: WorldPos,
    padding_mm: i64,
) -> Vec<&'a RoadSegment> {
    segments
        .values()
        .filter(|segment| {
            let segment_start = nodes
                .get(&segment.start_node())
                .expect("segment start node must exist")
                .position();
            let segment_end = nodes
                .get(&segment.end_node())
                .expect("segment end node must exist")
                .position();
            expanded_bounds_intersect(start, end, segment_start, segment_end, padding_mm)
        })
        .collect()
}

fn segment_positions_in(
    nodes: &BTreeMap<NodeId, RoadNode>,
    segment: &RoadSegment,
) -> (WorldPos, WorldPos) {
    (
        nodes
            .get(&segment.start_node())
            .expect("segment start node must exist")
            .position(),
        nodes
            .get(&segment.end_node())
            .expect("segment end node must exist")
            .position(),
    )
}

fn validate_final_topology(
    nodes: &BTreeMap<NodeId, RoadNode>,
    segments: &BTreeMap<SegmentId, RoadSegment>,
    changed_segment_ids: &BTreeSet<SegmentId>,
    created_node_ids: &[NodeId],
) -> Result<(), RoadError> {
    for changed_id in changed_segment_ids {
        let changed = segments
            .get(changed_id)
            .ok_or(RoadError::InvalidIntersection)?;
        let (changed_start, changed_end) = segment_positions_in(nodes, changed);
        for other in segments.values() {
            if other.id() == changed.id() {
                continue;
            }
            let (other_start, other_end) = segment_positions_in(nodes, other);
            if positive_collinear_overlap(
                changed_start,
                changed_end,
                other_start,
                other_end,
            ) {
                return Err(RoadError::InvalidIntersection);
            }
            if segments_intersect(changed_start, changed_end, other_start, other_end)
                && !segments_share_endpoint(changed, other)
            {
                return Err(RoadError::InvalidIntersection);
            }
        }

        for node in candidate_nodes_in(
            nodes,
            changed_start,
            changed_end,
            ROAD_SNAP_DISTANCE_MM,
        ) {
            if node.id() == changed.start_node() || node.id() == changed.end_node() {
                continue;
            }
            if point_within_segment_radius(
                node.position(),
                changed_start,
                changed_end,
                ROAD_SNAP_DISTANCE_MM,
            ) {
                return Err(RoadError::InvalidIntersection);
            }
        }
    }

    for node_id in created_node_ids {
        let node = nodes.get(node_id).ok_or(RoadError::InvalidIntersection)?;
        for segment in candidate_segments_in(
            nodes,
            segments,
            node.position(),
            node.position(),
            ROAD_SNAP_DISTANCE_MM,
        ) {
            if segment.start_node() == node.id() || segment.end_node() == node.id() {
                continue;
            }
            let (start, end) = segment_positions_in(nodes, segment);
            if point_within_segment_radius(
                node.position(),
                start,
                end,
                ROAD_SNAP_DISTANCE_MM,
            ) {
                return Err(RoadError::InvalidIntersection);
            }
        }
    }

    Ok(())
}

fn segments_share_endpoint(first: &RoadSegment, second: &RoadSegment) -> bool {
    first.start_node() == second.start_node()
        || first.start_node() == second.end_node()
        || first.end_node() == second.start_node()
        || first.end_node() == second.end_node()
}

fn allocate_node_id(next_id: &mut u64) -> Result<NodeId, RoadError> {
    let allocated = *next_id;
    *next_id = (*next_id)
        .checked_add(1)
        .ok_or(RoadError::InvalidIntersection)?;
    Ok(NodeId::new(allocated))
}

fn allocate_segment_id(next_id: &mut u64) -> Result<SegmentId, RoadError> {
    let allocated = *next_id;
    *next_id = next_id
        .checked_add(1)
        .ok_or(RoadError::InvalidIntersection)?;
    Ok(SegmentId::new(allocated))
}

/// Plans and applies each command against the network left by the previous command in this tick.
pub(super) fn process_road_commands(
    mut commands: MessageReader<RoadCommand>,
    mut results: MessageWriter<RoadCommandResult>,
    mut network: ResMut<RoadNetwork>,
) {
    for command in commands.read().copied() {
        let result = network.plan(command).and_then(|plan| network.apply(plan));
        results.write(RoadCommandResult {
            command_id: command.id(),
            result,
        });
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::{RoadNetwork, RoadPlan};
    use crate::road::messages::{RoadCommand, RoadCommandId, RoadError, RoadOutcome};
    use crate::road::types::{NodeId, ROAD_WORLD_BOUND_MM, RoadTypeId, SegmentId, WorldPos};

    fn p(x: i64, z: i64) -> WorldPos {
        WorldPos::new(x, 0, z)
    }

    fn command(start: WorldPos, end: WorldPos, id: u64) -> RoadCommand {
        RoadCommand::BuildStraight {
            id: RoadCommandId::new(id),
            start,
            end,
            road_type: RoadTypeId::new(1),
        }
    }

    fn build(
        network: &mut RoadNetwork,
        start: WorldPos,
        end: WorldPos,
        id: u64,
    ) -> Result<RoadOutcome, RoadError> {
        let revision = network.revision();
        let plan = network.plan(command(start, end, id))?;
        let outcome = network.apply(plan)?;
        assert_eq!(network.revision(), revision + 1);
        crate::road::invariant_tests::assert_invariants(network);
        Ok(outcome)
    }

    fn remove(network: &mut RoadNetwork, segment_id: SegmentId) -> Result<RoadOutcome, RoadError> {
        let revision = network.revision();
        let plan = network.plan(RoadCommand::RemoveSegment {
            id: RoadCommandId::new(500),
            segment_id,
        })?;
        let outcome = network.apply(plan)?;
        assert_eq!(network.revision(), revision + 1);
        crate::road::invariant_tests::assert_invariants(network);
        Ok(outcome)
    }

    fn assert_rejected_unchanged(
        network: &mut RoadNetwork,
        start: WorldPos,
        end: WorldPos,
        expected: RoadError,
    ) {
        let before = network.clone();
        assert_eq!(build(network, start, end, 90), Err(expected));
        assert_eq!(*network, before);
        crate::road::invariant_tests::assert_invariants(network);
    }

    fn two_node_road() -> (RoadNetwork, SegmentId, NodeId, NodeId) {
        let mut network = RoadNetwork::default();
        let outcome = build(&mut network, p(0, 0), p(20_000, 0), 1).unwrap();
        assert_eq!(outcome.created_nodes, vec![NodeId::new(1), NodeId::new(2)]);
        assert_eq!(outcome.created_segments, vec![SegmentId::new(1)]);
        crate::road::invariant_tests::assert_invariants(&network);
        (network, SegmentId::new(1), NodeId::new(1), NodeId::new(2))
    }

    #[test]
    fn basic_build_and_existing_node_reuse() {
        let mut network = RoadNetwork::default();
        let first = build(&mut network, p(0, 0), p(8_000, 0), 1).unwrap();
        assert_eq!(first.created_nodes, vec![NodeId::new(1), NodeId::new(2)]);
        assert_eq!(first.created_segments, vec![SegmentId::new(1)]);
        assert_eq!(network.nodes().count(), 2);
        assert_eq!(network.segments().count(), 1);
        crate::road::invariant_tests::assert_invariants(&network);

        let second = build(&mut network, p(8_000, 0), p(16_000, 0), 2).unwrap();
        assert_eq!(second.created_nodes, vec![NodeId::new(3)]);
        assert_eq!(second.created_segments, vec![SegmentId::new(2)]);
        assert_eq!(network.nodes().count(), 3);
        assert_eq!(network.segments().count(), 2);
        crate::road::invariant_tests::assert_invariants(&network);
    }

    #[test]
    fn exact_minimum_length_is_valid_and_one_millimetre_short_is_rejected() {
        let mut network = RoadNetwork::default();
        build(&mut network, p(0, 0), p(8_000, 0), 1).unwrap();
        crate::road::invariant_tests::assert_invariants(&network);
        let before = network.clone();
        assert_eq!(
            build(&mut network, p(30_000, 0), p(37_999, 0), 2),
            Err(RoadError::TooShort)
        );
        assert_eq!(network, before);
    }

    #[test]
    fn world_bounds_are_inclusive_and_one_millimetre_outside_is_rejected() {
        let mut network = RoadNetwork::default();
        build(
            &mut network,
            p(-ROAD_WORLD_BOUND_MM, -ROAD_WORLD_BOUND_MM),
            p(-ROAD_WORLD_BOUND_MM + 8_000, -ROAD_WORLD_BOUND_MM),
            1,
        )
        .unwrap();
        build(
            &mut network,
            p(ROAD_WORLD_BOUND_MM - 8_000, ROAD_WORLD_BOUND_MM),
            p(ROAD_WORLD_BOUND_MM, ROAD_WORLD_BOUND_MM),
            2,
        )
        .unwrap();
        crate::road::invariant_tests::assert_invariants(&network);

        let before = network.clone();
        assert_eq!(
            build(
                &mut network,
                p(ROAD_WORLD_BOUND_MM + 1, 0),
                p(ROAD_WORLD_BOUND_MM + 9_001, 0),
                3
            ),
            Err(RoadError::OutOfBounds)
        );
        assert_eq!(network, before);
        let before = network.clone();
        assert_eq!(
            build(&mut network, WorldPos::new(0, 1, 0), p(8_000, 0), 4),
            Err(RoadError::OutOfBounds)
        );
        assert_eq!(network, before);
        let before = network.clone();
        assert_eq!(
            build(
                &mut network,
                p(-ROAD_WORLD_BOUND_MM - 1, 0),
                p(-ROAD_WORLD_BOUND_MM - 9_001, 0),
                5
            ),
            Err(RoadError::OutOfBounds)
        );
        assert_eq!(network, before);
    }

    #[test]
    fn node_snap_radius_is_inclusive_and_one_millimetre_outside_is_not_snapped() {
        let mut network = RoadNetwork::default();
        build(&mut network, p(0, 0), p(20_000, 0), 1).unwrap();

        let within = build(&mut network, p(20_000, 4_000), p(28_000, 4_000), 2).unwrap();
        assert_eq!(within.created_nodes, vec![NodeId::new(3)]);
        assert_eq!(
            network
                .node(NodeId::new(2))
                .unwrap()
                .incident_segments()
                .len(),
            2
        );
        crate::road::invariant_tests::assert_invariants(&network);

        let mut separate = RoadNetwork::default();
        build(&mut separate, p(0, 0), p(20_000, 0), 1).unwrap();
        let outside = build(&mut separate, p(20_000, 4_001), p(28_000, 4_001), 2).unwrap();
        assert_eq!(outside.created_nodes, vec![NodeId::new(3), NodeId::new(4)]);
        crate::road::invariant_tests::assert_invariants(&separate);
    }

    #[test]
    fn requested_length_is_checked_before_snapping_can_stretch_the_segment() {
        let mut network = RoadNetwork::default();
        build(&mut network, p(0, 0), p(12_000, 0), 1).unwrap();
        assert_rejected_unchanged(&mut network, p(3_000, 0), p(9_000, 0), RoadError::TooShort);
    }

    #[test]
    fn snap_tie_chooses_the_smaller_node_id() {
        let mut network = RoadNetwork::default();
        build(&mut network, p(0, 0), p(8_000, 0), 1).unwrap();
        let endpoint = network.resolve_node_endpoint(p(4_000, 0));
        assert_eq!(endpoint.node_id, Some(NodeId::new(1)));
        assert_eq!(endpoint.position, p(0, 0));
    }

    #[test]
    fn overlap_rejects_duplicate_partial_contained_and_reversed_segments() {
        let cases = [
            (p(0, 0), p(20_000, 0)),      // exact duplicate
            (p(10_000, 0), p(30_000, 0)), // partial overlap
            (p(-5_000, 0), p(25_000, 0)), // contains the old segment
            (p(20_000, 0), p(0, 0)),      // reversed duplicate
        ];

        for (start, end) in cases {
            let (mut network, _, _, _) = two_node_road();
            assert_rejected_unchanged(&mut network, start, end, RoadError::Overlapping);
        }
    }

    #[test]
    fn both_endpoints_on_the_same_existing_segment_are_overlapping() {
        let (mut network, _, _, _) = two_node_road();
        assert_rejected_unchanged(
            &mut network,
            p(4_000, 0),
            p(16_000, 0),
            RoadError::Overlapping,
        );
    }

    #[test]
    fn collinear_touch_at_a_shared_node_is_valid() {
        let mut network = RoadNetwork::default();
        build(&mut network, p(0, 0), p(8_000, 0), 1).unwrap();
        build(&mut network, p(8_000, 0), p(16_000, 0), 2).unwrap();
        assert_eq!(network.nodes().count(), 3);
        assert_eq!(network.segments().count(), 2);
        crate::road::invariant_tests::assert_invariants(&network);
    }

    #[test]
    fn crossing_t_junction_and_existing_node_pass_through_are_rejected() {
        let mut crossing = RoadNetwork::default();
        build(&mut crossing, p(0, 0), p(20_000, 0), 1).unwrap();
        assert_rejected_unchanged(
            &mut crossing,
            p(10_000, -10_000),
            p(10_000, 10_000),
            RoadError::InvalidIntersection,
        );

        let mut t_junction = RoadNetwork::default();
        build(&mut t_junction, p(0, 0), p(20_000, 0), 1).unwrap();
        assert_rejected_unchanged(
            &mut t_junction,
            p(10_000, 0),
            p(10_000, 10_000),
            RoadError::InvalidIntersection,
        );

        let mut pass_through = RoadNetwork::default();
        build(&mut pass_through, p(0, 0), p(10_000, 0), 1).unwrap();
        build(&mut pass_through, p(10_000, 0), p(20_000, 0), 2).unwrap();
        assert_rejected_unchanged(
            &mut pass_through,
            p(10_000, -10_000),
            p(10_000, 10_000),
            RoadError::InvalidIntersection,
        );
    }

    #[test]
    fn an_endpoint_near_a_segment_body_without_node_snap_is_rejected() {
        let mut network = RoadNetwork::default();
        build(&mut network, p(0, 0), p(20_000, 0), 1).unwrap();
        assert_rejected_unchanged(
            &mut network,
            p(10_000, 4_000),
            p(10_000, 12_000),
            RoadError::InvalidIntersection,
        );
    }

    #[test]
    fn endpoint_body_proximity_just_outside_four_metres_is_not_rejected() {
        let mut network = RoadNetwork::default();
        build(&mut network, p(0, 0), p(20_000, 0), 1).unwrap();
        let outcome = build(&mut network, p(10_000, 4_001), p(10_000, 12_001), 2).unwrap();
        assert_eq!(outcome.created_nodes, vec![NodeId::new(3), NodeId::new(4)]);
        crate::road::invariant_tests::assert_invariants(&network);
    }

    #[test]
    fn remove_deletes_isolated_nodes_and_preserves_nodes_still_in_use() {
        let mut network = RoadNetwork::default();
        build(&mut network, p(0, 0), p(8_000, 0), 1).unwrap();
        build(&mut network, p(8_000, 0), p(16_000, 0), 2).unwrap();
        let outcome = remove(&mut network, SegmentId::new(1)).unwrap();
        assert_eq!(outcome.removed_segments, vec![SegmentId::new(1)]);
        assert_eq!(outcome.removed_nodes, vec![NodeId::new(1)]);
        assert!(network.node(NodeId::new(1)).is_none());
        assert!(network.node(NodeId::new(2)).is_some());
        assert_eq!(network.nodes().count(), 2);
        assert_eq!(network.segments().count(), 1);
        crate::road::invariant_tests::assert_invariants(&network);

        let outcome = remove(&mut network, SegmentId::new(2)).unwrap();
        assert_eq!(outcome.removed_nodes, vec![NodeId::new(2), NodeId::new(3)]);
        assert_eq!(network.nodes().count(), 0);
        assert_eq!(network.segments().count(), 0);
        crate::road::invariant_tests::assert_invariants(&network);
    }

    #[test]
    fn remove_missing_segment_is_rejected_without_mutation() {
        let (mut network, _, _, _) = two_node_road();
        let before = network.clone();
        assert_eq!(
            remove(&mut network, SegmentId::new(99)),
            Err(RoadError::SegmentNotFound)
        );
        assert_eq!(network, before);
        crate::road::invariant_tests::assert_invariants(&network);
    }

    #[test]
    fn removed_identifiers_are_never_reused() {
        let mut network = RoadNetwork::default();
        build(&mut network, p(0, 0), p(8_000, 0), 1).unwrap();
        remove(&mut network, SegmentId::new(1)).unwrap();
        let outcome = build(&mut network, p(20_000, 0), p(28_000, 0), 2).unwrap();
        assert_eq!(outcome.created_nodes, vec![NodeId::new(3), NodeId::new(4)]);
        assert_eq!(outcome.created_segments, vec![SegmentId::new(2)]);
        crate::road::invariant_tests::assert_invariants(&network);
    }

    #[test]
    fn a_stale_plan_is_the_only_apply_rejection_and_does_not_mutate() {
        let mut network = RoadNetwork::default();
        let stale = network.plan(command(p(0, 0), p(8_000, 0), 1)).unwrap();
        build(&mut network, p(20_000, 0), p(28_000, 0), 2).unwrap();
        let before = network.clone();
        assert_eq!(network.apply(stale), Err(RoadError::StalePlan));
        assert_eq!(network, before);
        crate::road::invariant_tests::assert_invariants(&network);
    }

    #[test]
    fn identical_ordered_sequences_produce_identical_networks_and_outcomes() {
        let run = || {
            let mut network = RoadNetwork::default();
            let first = build(&mut network, p(0, 0), p(8_000, 0), 1).unwrap();
            let second = build(&mut network, p(8_000, 0), p(16_000, 0), 2).unwrap();
            let third = remove(&mut network, SegmentId::new(1)).unwrap();
            crate::road::invariant_tests::assert_invariants(&network);
            (network, vec![first, second, third])
        };

        assert_eq!(run(), run());
    }

    #[test]
    fn all_rejected_builds_preserve_allocators_and_revision() {
        let (mut network, _, _, _) = two_node_road();
        for (start, end, expected) in [
            (p(0, 0), p(2_000, 0), RoadError::TooShort),
            (p(5_000, 0), p(15_000, 0), RoadError::Overlapping),
            (
                p(10_000, -10_000),
                p(10_000, 10_000),
                RoadError::InvalidIntersection,
            ),
            (
                p(0, ROAD_WORLD_BOUND_MM + 1),
                p(8_000, ROAD_WORLD_BOUND_MM + 1),
                RoadError::OutOfBounds,
            ),
        ] {
            assert_rejected_unchanged(&mut network, start, end, expected);
        }
    }

    #[test]
    fn planning_is_read_only() {
        let (network, _, _, _) = two_node_road();
        let before = network.clone();
        let plan: RoadPlan = network
            .plan(command(p(20_000, 0), p(28_000, 0), 1))
            .unwrap();
        assert_eq!(network, before);
        assert_eq!(plan.base_revision, network.revision);
        assert_eq!(plan.outcome.created_segments, vec![SegmentId::new(2)]);
    }
}
