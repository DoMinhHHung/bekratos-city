//! Read-only road planning and atomic application of validated plans.

use std::collections::BTreeMap;

use bevy_ecs::prelude::{MessageReader, MessageWriter, ResMut};

use super::geometry::{
    expanded_bounds_intersect, point_on_segment, positive_collinear_overlap,
    projection_within_radius, segments_intersect, squared_distance,
};
use super::messages::{RoadCommand, RoadCommandResult, RoadError, RoadOutcome};
use super::network::RoadNetwork;
use super::types::{
    NodeId, ROAD_MIN_SEGMENT_LENGTH_MM, ROAD_SNAP_DISTANCE_MM, ROAD_WORLD_BOUND_MM, RoadGeometry,
    RoadNode, RoadSegment, RoadTypeId, SegmentId, WorldPos,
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
    snapped_to_node: bool,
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

        let start = self.resolve_node_endpoint(start_input);
        let end = self.resolve_node_endpoint(end_input);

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

        // Overlap is intentionally checked before every topology-intersection rejection.
        for &segment in &candidates {
            let (old_start, old_end) = self.segment_positions(segment);
            if positive_collinear_overlap(start.position, end.position, old_start, old_end)
                || (point_on_segment(start.position, old_start, old_end)
                    && point_on_segment(end.position, old_start, old_end))
            {
                return Err(RoadError::Overlapping);
            }
        }

        self.validate_no_intersections(start, end, &candidates)?;

        let mut next_node_id = self.next_node_id;
        let mut next_segment_id = self.next_segment_id;
        let start_node = match start.node_id {
            Some(node_id) => node_id,
            None => allocate_node_id(&mut next_node_id)?,
        };
        let end_node = match end.node_id {
            Some(node_id) => node_id,
            None => allocate_node_id(&mut next_node_id)?,
        };
        let segment_id = allocate_segment_id(&mut next_segment_id)?;

        let mut touched_nodes = BTreeMap::new();
        for (node_id, endpoint) in [(start_node, start), (end_node, end)] {
            touched_nodes.entry(node_id).or_insert_with(|| {
                if endpoint.snapped_to_node {
                    self.node(node_id)
                        .expect("resolved node must exist")
                        .clone()
                } else {
                    RoadNode::new(node_id, endpoint.position)
                }
            });
        }

        for node in touched_nodes.values_mut() {
            node.connect_segment(segment_id);
        }

        let segment = RoadSegment::new(
            segment_id,
            start_node,
            end_node,
            road_type,
            RoadGeometry::Straight,
        );

        let created_nodes = [start, end]
            .into_iter()
            .zip([start_node, end_node])
            .filter(|(endpoint, _)| !endpoint.snapped_to_node)
            .map(|(_, node_id)| node_id)
            .collect::<Vec<_>>();

        let next_revision = self
            .revision
            .checked_add(1)
            .ok_or(RoadError::InvalidIntersection)?;

        Ok(RoadPlan {
            base_revision: self.revision,
            next_revision,
            node_upserts: touched_nodes.into_values().collect(),
            segment_upserts: vec![segment],
            removed_segments: Vec::new(),
            removed_nodes: Vec::new(),
            next_node_id,
            next_segment_id,
            outcome: RoadOutcome {
                created_nodes,
                created_segments: vec![segment_id],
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

    fn resolve_node_endpoint(&self, position: WorldPos) -> ResolvedEndpoint {
        let snap_squared = i128::from(ROAD_SNAP_DISTANCE_MM).pow(2);
        let nearest = self
            .nodes()
            .map(|node| (squared_distance(position, node.position()), node))
            .filter(|(distance, _)| *distance <= snap_squared)
            .map(|(distance, node)| (distance, node.id(), node.position()))
            .min_by_key(|(distance, node_id, _)| (*distance, *node_id));

        match nearest {
            Some((_, node_id, snapped_position)) => ResolvedEndpoint {
                position: snapped_position,
                node_id: Some(node_id),
                snapped_to_node: true,
            },
            None => ResolvedEndpoint {
                position,
                node_id: None,
                snapped_to_node: false,
            },
        }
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

    fn validate_no_intersections(
        &self,
        start: ResolvedEndpoint,
        end: ResolvedEndpoint,
        candidates: &[&RoadSegment],
    ) -> Result<(), RoadError> {
        for node in self.nodes() {
            let position = node.position();
            if position != start.position
                && position != end.position
                && point_on_segment(position, start.position, end.position)
            {
                return Err(RoadError::InvalidIntersection);
            }
        }

        for &segment in candidates {
            let (old_start, old_end) = self.segment_positions(segment);
            if segments_intersect(start.position, end.position, old_start, old_end)
                && !shares_endpoint_node(start, end, segment, old_start, old_end)
            {
                return Err(RoadError::InvalidIntersection);
            }

            if (!start.snapped_to_node
                && projection_within_radius(
                    start.position,
                    old_start,
                    old_end,
                    ROAD_SNAP_DISTANCE_MM,
                ))
                || (!end.snapped_to_node
                    && projection_within_radius(
                        end.position,
                        old_start,
                        old_end,
                        ROAD_SNAP_DISTANCE_MM,
                    ))
            {
                return Err(RoadError::InvalidIntersection);
            }
        }

        Ok(())
    }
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
    use crate::road::geometry::{positive_collinear_overlap, segments_intersect, squared_distance};
    use crate::road::messages::{RoadCommand, RoadCommandId, RoadError, RoadOutcome};
    use crate::road::types::{
        NodeId, ROAD_MIN_SEGMENT_LENGTH_MM, ROAD_WORLD_BOUND_MM, RoadGeometry, RoadTypeId,
        SegmentId, WorldPos,
    };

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
        assert_invariants(network);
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
        assert_invariants(network);
        Ok(outcome)
    }

    pub(crate) fn assert_invariants(network: &RoadNetwork) {
        for node in network.nodes() {
            let position = node.position();
            assert_eq!(position.y, 0);
            assert!(position.x.abs() <= ROAD_WORLD_BOUND_MM);
            assert!(position.z.abs() <= ROAD_WORLD_BOUND_MM);
            for segment_id in node.incident_segments() {
                let segment = network
                    .segment(*segment_id)
                    .expect("incident segment exists");
                assert!(
                    segment.start_node() == node.id() || segment.end_node() == node.id(),
                    "incident set must contain only segments that reference this node"
                );
            }
        }

        for segment in network.segments() {
            assert_ne!(segment.start_node(), segment.end_node());
            assert_eq!(segment.geometry(), RoadGeometry::Straight);
            let start = network
                .node(segment.start_node())
                .expect("start node exists");
            let end = network.node(segment.end_node()).expect("end node exists");
            assert!(start.incident_segments().contains(&segment.id()));
            assert!(end.incident_segments().contains(&segment.id()));
            assert!(
                squared_distance(start.position(), end.position())
                    >= i128::from(ROAD_MIN_SEGMENT_LENGTH_MM).pow(2)
            );
            assert!(segment.id().get() < network.next_segment_id);
        }

        for node in network.nodes() {
            assert!(node.id().get() < network.next_node_id);
        }

        let segments: Vec<_> = network.segments().collect();
        for (index, first) in segments.iter().enumerate() {
            let first_start = network.node(first.start_node()).unwrap().position();
            let first_end = network.node(first.end_node()).unwrap().position();
            for second in segments.iter().skip(index + 1) {
                let second_start = network.node(second.start_node()).unwrap().position();
                let second_end = network.node(second.end_node()).unwrap().position();
                assert!(!positive_collinear_overlap(
                    first_start,
                    first_end,
                    second_start,
                    second_end
                ));
                if segments_intersect(first_start, first_end, second_start, second_end) {
                    let shared_node =
                        [first.start_node(), first.end_node()]
                            .into_iter()
                            .any(|node_id| {
                                node_id == second.start_node() || node_id == second.end_node()
                            });
                    assert!(shared_node, "segments may intersect only at a shared node");
                }
            }
        }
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
        assert_invariants(network);
    }

    fn two_node_road() -> (RoadNetwork, SegmentId, NodeId, NodeId) {
        let mut network = RoadNetwork::default();
        let outcome = build(&mut network, p(0, 0), p(20_000, 0), 1).unwrap();
        assert_eq!(outcome.created_nodes, vec![NodeId::new(1), NodeId::new(2)]);
        assert_eq!(outcome.created_segments, vec![SegmentId::new(1)]);
        assert_invariants(&network);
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
        assert_invariants(&network);

        let second = build(&mut network, p(8_000, 0), p(16_000, 0), 2).unwrap();
        assert_eq!(second.created_nodes, vec![NodeId::new(3)]);
        assert_eq!(second.created_segments, vec![SegmentId::new(2)]);
        assert_eq!(network.nodes().count(), 3);
        assert_eq!(network.segments().count(), 2);
        assert_invariants(&network);
    }

    #[test]
    fn exact_minimum_length_is_valid_and_one_millimetre_short_is_rejected() {
        let mut network = RoadNetwork::default();
        build(&mut network, p(0, 0), p(8_000, 0), 1).unwrap();
        assert_invariants(&network);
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
        assert_invariants(&network);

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
        assert_invariants(&network);

        let mut separate = RoadNetwork::default();
        build(&mut separate, p(0, 0), p(20_000, 0), 1).unwrap();
        let outside = build(&mut separate, p(20_000, 4_001), p(28_000, 4_001), 2).unwrap();
        assert_eq!(outside.created_nodes, vec![NodeId::new(3), NodeId::new(4)]);
        assert_invariants(&separate);
    }

    #[test]
    fn requested_length_is_checked_before_snapping_can_stretch_the_segment() {
        let (mut network, _, _, _) = two_node_road();
        build(&mut network, p(20_000, 0), p(32_000, 0), 2).unwrap();
        assert_rejected_unchanged(
            &mut network,
            p(3_000, 0),
            p(9_000, 0),
            RoadError::TooShort,
        );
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
        assert_invariants(&network);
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
        assert_invariants(&network);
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
        assert_invariants(&network);

        let outcome = remove(&mut network, SegmentId::new(2)).unwrap();
        assert_eq!(outcome.removed_nodes, vec![NodeId::new(2), NodeId::new(3)]);
        assert_eq!(network.nodes().count(), 0);
        assert_eq!(network.segments().count(), 0);
        assert_invariants(&network);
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
        assert_invariants(&network);
    }

    #[test]
    fn removed_identifiers_are_never_reused() {
        let mut network = RoadNetwork::default();
        build(&mut network, p(0, 0), p(8_000, 0), 1).unwrap();
        remove(&mut network, SegmentId::new(1)).unwrap();
        let outcome = build(&mut network, p(20_000, 0), p(28_000, 0), 2).unwrap();
        assert_eq!(outcome.created_nodes, vec![NodeId::new(3), NodeId::new(4)]);
        assert_eq!(outcome.created_segments, vec![SegmentId::new(2)]);
        assert_invariants(&network);
    }

    #[test]
    fn a_stale_plan_is_the_only_apply_rejection_and_does_not_mutate() {
        let mut network = RoadNetwork::default();
        let stale = network.plan(command(p(0, 0), p(8_000, 0), 1)).unwrap();
        build(&mut network, p(20_000, 0), p(28_000, 0), 2).unwrap();
        let before = network.clone();
        assert_eq!(network.apply(stale), Err(RoadError::StalePlan));
        assert_eq!(network, before);
        assert_invariants(&network);
    }

    #[test]
    fn identical_ordered_sequences_produce_identical_networks_and_outcomes() {
        let run = || {
            let mut network = RoadNetwork::default();
            let first = build(&mut network, p(0, 0), p(8_000, 0), 1).unwrap();
            let second = build(&mut network, p(8_000, 0), p(16_000, 0), 2).unwrap();
            let third = remove(&mut network, SegmentId::new(1)).unwrap();
            assert_invariants(&network);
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
