//! Independent test oracle for the road network invariants.
//!
//! This module intentionally reimplements integer predicates. It must not import or call
//! anything from road::geometry or road::plan; its job is to check their results independently.

use super::messages::{RoadCommand, RoadCommandId, RoadError, RoadOutcome};
use super::network::RoadNetwork;
use super::types::{
    NodeId, ROAD_MIN_SEGMENT_LENGTH_MM, ROAD_SNAP_DISTANCE_MM, ROAD_WORLD_BOUND_MM, RoadGeometry,
    RoadNode, RoadSegment, RoadTypeId, SegmentId, WorldPos,
};

fn orient(a: WorldPos, b: WorldPos, c: WorldPos) -> i128 {
    let ab_x = i128::from(b.x) - i128::from(a.x);
    let ab_z = i128::from(b.z) - i128::from(a.z);
    let ac_x = i128::from(c.x) - i128::from(a.x);
    let ac_z = i128::from(c.z) - i128::from(a.z);
    ab_x * ac_z - ab_z * ac_x
}

fn segments_intersect(a: WorldPos, b: WorldPos, c: WorldPos, d: WorldPos) -> bool {
    let r_x = i128::from(b.x) - i128::from(a.x);
    let r_z = i128::from(b.z) - i128::from(a.z);
    let s_x = i128::from(d.x) - i128::from(c.x);
    let s_z = i128::from(d.z) - i128::from(c.z);
    let offset_x = i128::from(c.x) - i128::from(a.x);
    let offset_z = i128::from(c.z) - i128::from(a.z);

    let mut denominator = r_x * s_z - r_z * s_x;
    let mut t_numerator = offset_x * s_z - offset_z * s_x;
    let mut u_numerator = offset_x * r_z - offset_z * r_x;

    if denominator == 0 {
        let first_collinearity = offset_x * r_z - offset_z * r_x;
        let second_collinearity = offset_x * s_z - offset_z * s_x;
        if first_collinearity != 0 || second_collinearity != 0 {
            return false;
        }
        if r_x == 0 && r_z == 0 && s_x == 0 && s_z == 0 {
            return a == c;
        }

        let use_x_axis = r_x.abs().max(s_x.abs()) >= r_z.abs().max(s_z.abs());
        let (a0, a1, c0, c1) = if use_x_axis {
            (a.x.min(b.x), a.x.max(b.x), c.x.min(d.x), c.x.max(d.x))
        } else {
            (a.z.min(b.z), a.z.max(b.z), c.z.min(d.z), c.z.max(d.z))
        };
        return a0.max(c0) <= a1.min(c1);
    }

    if denominator < 0 {
        denominator = -denominator;
        t_numerator = -t_numerator;
        u_numerator = -u_numerator;
    }

    !opposite_signs(t_numerator, denominator)
        && !opposite_signs(denominator - t_numerator, denominator)
        && !opposite_signs(u_numerator, denominator)
        && !opposite_signs(denominator - u_numerator, denominator)
}

fn positive_collinear_overlap(a: WorldPos, b: WorldPos, c: WorldPos, d: WorldPos) -> bool {
    if orient(a, b, c) != 0 || orient(a, b, d) != 0 {
        return false;
    }

    let dx = (i128::from(b.x) - i128::from(a.x)).abs();
    let dz = (i128::from(b.z) - i128::from(a.z)).abs();
    let (a0, a1, c0, c1) = if dx >= dz {
        (
            i128::from(a.x.min(b.x)),
            i128::from(a.x.max(b.x)),
            i128::from(c.x.min(d.x)),
            i128::from(c.x.max(d.x)),
        )
    } else {
        (
            i128::from(a.z.min(b.z)),
            i128::from(a.z.max(b.z)),
            i128::from(c.z.min(d.z)),
            i128::from(c.z.max(d.z)),
        )
    };

    a0.max(c0) < a1.min(c1)
}

fn squared_distance(a: WorldPos, b: WorldPos) -> i128 {
    let dx = i128::from(a.x) - i128::from(b.x);
    let dz = i128::from(a.z) - i128::from(b.z);
    dx * dx + dz * dz
}

/// Tests point-to-finite-segment distance with exact integer comparisons.
/// The closed endpoint regions are included; no floating-point projection is used.
fn point_within_segment_radius(p: WorldPos, a: WorldPos, b: WorldPos, radius_mm: i64) -> bool {
    let dx = i128::from(b.x) - i128::from(a.x);
    let dz = i128::from(b.z) - i128::from(a.z);
    let px = i128::from(p.x) - i128::from(a.x);
    let pz = i128::from(p.z) - i128::from(a.z);
    let length_squared = dx * dx + dz * dz;
    let radius_squared = i128::from(radius_mm).pow(2);

    if length_squared == 0 {
        return px * px + pz * pz <= radius_squared;
    }

    let dot = px * dx + pz * dz;
    if dot <= 0 {
        return squared_distance(p, a) <= radius_squared;
    }
    if dot >= length_squared {
        return squared_distance(p, b) <= radius_squared;
    }

    let cross = dx * pz - dz * px;
    cross * cross <= radius_squared * length_squared
}

fn opposite_signs(a: i128, b: i128) -> bool {
    (a < 0 && b > 0) || (a > 0 && b < 0)
}

/// Checks invariants 1–9 without reusing production geometry or planning code.
pub(crate) fn check_invariants(network: &RoadNetwork) -> Result<(), String> {
    for (key, node) in &network.nodes {
        if *key != node.id() {
            return Err("invariant 7: node map key differs from node ID".to_owned());
        }
        let position = node.position();
        if position.y != 0
            || !(-ROAD_WORLD_BOUND_MM..=ROAD_WORLD_BOUND_MM).contains(&position.x)
            || !(-ROAD_WORLD_BOUND_MM..=ROAD_WORLD_BOUND_MM).contains(&position.z)
        {
            return Err("invariant 6: node position is out of bounds or not planar".to_owned());
        }
        if node.id().get() >= network.next_node_id {
            return Err("invariant 7: node allocator is not ahead of every live node".to_owned());
        }

        for segment_id in node.incident_segments() {
            let Some(segment) = network.segments.get(segment_id) else {
                return Err("invariant 3: node references a missing segment".to_owned());
            };
            if segment.start_node() != node.id() && segment.end_node() != node.id() {
                return Err(
                    "invariant 3: node references a segment that does not contain it".to_owned(),
                );
            }
        }
    }

    for (key, segment) in &network.segments {
        if *key != segment.id() {
            return Err("invariant 7: segment map key differs from segment ID".to_owned());
        }
        if segment.id().get() >= network.next_segment_id {
            return Err(
                "invariant 7: segment allocator is not ahead of every live segment".to_owned(),
            );
        }
        if segment.start_node() == segment.end_node() {
            return Err("invariant 4: segment has identical endpoint nodes".to_owned());
        }
        if segment.geometry() != RoadGeometry::Straight {
            return Err("invariant 4: M1a segment is not straight".to_owned());
        }

        let Some(start) = network.nodes.get(&segment.start_node()) else {
            return Err("invariant 1: segment start node is missing".to_owned());
        };
        let Some(end) = network.nodes.get(&segment.end_node()) else {
            return Err("invariant 1: segment end node is missing".to_owned());
        };
        if !start.incident_segments().contains(&segment.id())
            || !end.incident_segments().contains(&segment.id())
        {
            return Err("invariant 2: segment is missing from endpoint adjacency".to_owned());
        }
        if squared_distance(start.position(), end.position())
            < i128::from(ROAD_MIN_SEGMENT_LENGTH_MM).pow(2)
        {
            return Err("invariant 4: segment is shorter than 8 m".to_owned());
        }
    }

    let segments: Vec<_> = network.segments.values().collect();
    for (index, first) in segments.iter().enumerate() {
        let first_start = network.nodes[&first.start_node()].position();
        let first_end = network.nodes[&first.end_node()].position();
        for second in segments.iter().skip(index + 1) {
            let second_start = network.nodes[&second.start_node()].position();
            let second_end = network.nodes[&second.end_node()].position();

            if positive_collinear_overlap(first_start, first_end, second_start, second_end) {
                return Err("invariant 5: two segments overlap by positive length".to_owned());
            }
            if segments_intersect(first_start, first_end, second_start, second_end) {
                let shared_endpoint = first.start_node() == second.start_node()
                    || first.start_node() == second.end_node()
                    || first.end_node() == second.start_node()
                    || first.end_node() == second.end_node();
                if !shared_endpoint {
                    return Err(
                        "invariant 8: segments touch without a shared endpoint node".to_owned()
                    );
                }
            }
        }
    }

    for node in network.nodes.values() {
        for segment in network.segments.values() {
            if segment.start_node() == node.id() || segment.end_node() == node.id() {
                continue;
            }
            let start = network.nodes[&segment.start_node()].position();
            let end = network.nodes[&segment.end_node()].position();
            if point_within_segment_radius(node.position(), start, end, ROAD_SNAP_DISTANCE_MM) {
                return Err(
                    "invariant 9: non-incident node is within or at 4 m of a finite segment"
                        .to_owned(),
                );
            }
        }
    }

    Ok(())
}

pub(crate) fn assert_invariants(network: &RoadNetwork) {
    if let Err(error) = check_invariants(network) {
        panic!("{error}");
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ResultCounts {
    success: usize,
    split_successes: usize,
    out_of_bounds: usize,
    too_short: usize,
    overlapping: usize,
    too_many_splits: usize,
    segment_not_found: usize,
    invalid_intersection: usize,
    stale_plan: usize,
}

impl ResultCounts {
    fn record(&mut self, result: &Result<RoadOutcome, RoadError>) {
        match result {
            Ok(outcome) => {
                self.success += 1;
                if !outcome.updated_segments.is_empty() {
                    self.split_successes += 1;
                }
            }
            Err(RoadError::OutOfBounds) => self.out_of_bounds += 1,
            Err(RoadError::TooShort) => self.too_short += 1,
            Err(RoadError::Overlapping) => self.overlapping += 1,
            Err(RoadError::TooManySplits) => self.too_many_splits += 1,
            Err(RoadError::SegmentNotFound) => self.segment_not_found += 1,
            Err(RoadError::InvalidIntersection) => self.invalid_intersection += 1,
            Err(RoadError::StalePlan) => self.stale_plan += 1,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct XorShift64(u64);

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 {
            0x9e37_79b9_7f4a_7c15
        } else {
            seed
        })
    }

    fn next(&mut self) -> u64 {
        let mut value = self.0;
        value ^= value << 13;
        value ^= value >> 7;
        value ^= value << 17;
        self.0 = value;
        value
    }

    fn range(&mut self, upper: u64) -> u64 {
        self.next() % upper
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SequenceRun {
    network: RoadNetwork,
    results: Vec<Result<RoadOutcome, RoadError>>,
    counts: ResultCounts,
}

fn random_coordinate(rng: &mut XorShift64) -> i64 {
    i64::try_from(rng.range(160_001)).expect("random coordinate fits in i64") - 80_000
}

fn random_nearby_offset(rng: &mut XorShift64) -> i64 {
    i64::try_from(rng.range(9_001)).expect("random offset fits in i64") - 4_500
}

fn random_position_near_topology(network: &RoadNetwork, rng: &mut XorShift64) -> Option<WorldPos> {
    if rng.range(2) == 0 {
        let nodes: Vec<_> = network.nodes().collect();
        if nodes.is_empty() {
            return None;
        }
        let node = nodes[rng.range(nodes.len() as u64) as usize];
        let position = node.position();
        return Some(WorldPos::new(
            position.x + random_nearby_offset(rng),
            0,
            position.z + random_nearby_offset(rng),
        ));
    }

    let segments: Vec<_> = network.segments().collect();
    if segments.is_empty() {
        return None;
    }
    let segment = segments[rng.range(segments.len() as u64) as usize];
    let start = network.node(segment.start_node())?.position();
    let end = network.node(segment.end_node())?.position();
    let parameter = i128::from(rng.range(1_000_001));
    let denominator = 1_000_000_i128;
    let along_x =
        i128::from(start.x) + (i128::from(end.x) - i128::from(start.x)) * parameter / denominator;
    let along_z =
        i128::from(start.z) + (i128::from(end.z) - i128::from(start.z)) * parameter / denominator;

    Some(WorldPos::new(
        i64::try_from(along_x).expect("point along segment x fits in i64")
            + random_nearby_offset(rng),
        0,
        i64::try_from(along_z).expect("point along segment z fits in i64")
            + random_nearby_offset(rng),
    ))
}

fn run_seeded_sequence(seed: u64, command_count: usize) -> SequenceRun {
    let mut rng = XorShift64::new(seed);
    let mut network = RoadNetwork::default();
    let mut results = Vec::with_capacity(command_count + 2);
    let mut counts = ResultCounts::default();
    let mut greatest_node_id = 0_u64;
    let mut greatest_segment_id = 0_u64;

    let prelude = [
        RoadCommand::BuildStraight {
            id: RoadCommandId::new(1),
            start: WorldPos::new(0, 0, 0),
            end: WorldPos::new(20_000, 0, 0),
            road_type: RoadTypeId::new(1),
        },
        RoadCommand::BuildStraight {
            id: RoadCommandId::new(2),
            start: WorldPos::new(10_000, -10_000, 0),
            end: WorldPos::new(10_000, 10_000, 0),
            road_type: RoadTypeId::new(1),
        },
    ];

    for (step, command) in prelude.into_iter().enumerate() {
        let before = network.clone();
        let result = network.plan(command).and_then(|plan| network.apply(plan));
        counts.record(&result);
        match &result {
            Ok(outcome) => {
                for node_id in &outcome.created_nodes {
                    assert!(node_id.get() > greatest_node_id);
                    greatest_node_id = node_id.get();
                }
                for segment_id in &outcome.created_segments {
                    assert!(segment_id.get() > greatest_segment_id);
                    greatest_segment_id = segment_id.get();
                }
            }
            Err(_) => assert_eq!(network, before, "prelude command {step} mutated network"),
        }
        assert_invariants(&network);
        results.push(result);
    }

    for (next_command_id, step) in (3_u64..).zip(0..command_count) {
        let remove_existing = step % 5 == 0 && network.segments().next().is_some();
        let command = if remove_existing {
            let segments: Vec<_> = network.segments().map(|segment| segment.id()).collect();
            let segment_id = segments[rng.range(segments.len() as u64) as usize];
            RoadCommand::RemoveSegment {
                id: RoadCommandId::new(next_command_id),
                segment_id,
            }
        } else {
            let (start, end) = if step % 37 == 0 {
                let sign = if rng.range(2) == 0 { -1_i64 } else { 1_i64 };
                let edge = sign * ROAD_WORLD_BOUND_MM;
                let z = (rng.range(21) as i64 - 10) * 5_000;
                (
                    WorldPos::new(edge, 0, z),
                    WorldPos::new(edge - sign * 10_000, 0, z),
                )
            } else if step % 53 == 0 {
                let sign = if rng.range(2) == 0 { -1_i64 } else { 1_i64 };
                let edge = sign * ROAD_WORLD_BOUND_MM;
                let z = (rng.range(21) as i64 - 10) * 5_000;
                (
                    WorldPos::new(edge - sign * 10_000, 0, z),
                    WorldPos::new(edge, 0, z + 10_000),
                )
            } else {
                let start =
                    random_position_near_topology(&network, &mut rng).unwrap_or_else(|| {
                        WorldPos::new(random_coordinate(&mut rng), 0, random_coordinate(&mut rng))
                    });
                let mut end =
                    random_position_near_topology(&network, &mut rng).unwrap_or_else(|| {
                        WorldPos::new(random_coordinate(&mut rng), 0, random_coordinate(&mut rng))
                    });
                if squared_distance(start, end) < i128::from(ROAD_MIN_SEGMENT_LENGTH_MM).pow(2) {
                    end = WorldPos::new(start.x + 10_000, 0, start.z);
                }
                (start, end)
            };

            RoadCommand::BuildStraight {
                id: RoadCommandId::new(next_command_id),
                start,
                end,
                road_type: RoadTypeId::new(1),
            }
        };

        let before = network.clone();
        let result = network.plan(command).and_then(|plan| network.apply(plan));
        counts.record(&result);

        match &result {
            Ok(outcome) => {
                for node_id in &outcome.created_nodes {
                    assert!(
                        node_id.get() > greatest_node_id,
                        "node ID was reused or allocated out of order for seed {seed}, step {step}"
                    );
                    greatest_node_id = node_id.get();
                }
                for segment_id in &outcome.created_segments {
                    assert!(
                        segment_id.get() > greatest_segment_id,
                        "segment ID reused or out of order for seed {seed}, step {step}"
                    );
                    greatest_segment_id = segment_id.get();
                }
            }
            Err(_) => assert_eq!(
                network, before,
                "rejected command mutated the network for seed {seed}, step {step}"
            ),
        }

        assert_invariants(&network);
        results.push(result);
    }

    SequenceRun {
        network,
        results,
        counts,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        NodeId, RoadNetwork, RoadNode, RoadSegment, RoadTypeId, SegmentId, WorldPos,
        assert_invariants, check_invariants, point_within_segment_radius, run_seeded_sequence,
        segments_intersect,
    };
    use crate::road::types::RoadGeometry;

    fn p(x: i64, z: i64) -> WorldPos {
        WorldPos::new(x, 0, z)
    }

    #[test]
    fn parametric_oracle_intersection_covers_crossings_touches_and_collinear_overlap() {
        assert!(segments_intersect(p(0, 0), p(10, 10), p(0, 10), p(10, 0)));
        assert!(segments_intersect(p(0, 0), p(10, 0), p(10, 0), p(20, 0)));
        assert!(segments_intersect(p(0, 0), p(20, 0), p(5, 0), p(15, 0)));
        assert!(!segments_intersect(p(0, 0), p(10, 0), p(11, 0), p(20, 0)));
        assert!(!segments_intersect(p(0, 0), p(10, 0), p(0, 1), p(10, 1)));
    }

    #[test]
    fn independent_oracle_detects_a_non_incident_node_near_a_segment() {
        let mut network = RoadNetwork::default();
        let start_id = NodeId::new(1);
        let end_id = NodeId::new(2);
        let near_id = NodeId::new(3);
        let segment_id = SegmentId::new(1);

        let mut start = RoadNode::new(start_id, p(0, 0));
        let mut end = RoadNode::new(end_id, p(20_000, 0));
        start.connect_segment(segment_id);
        end.connect_segment(segment_id);

        network.nodes.insert(start_id, start);
        network.nodes.insert(end_id, end);
        network
            .nodes
            .insert(near_id, RoadNode::new(near_id, p(10_000, 1)));
        network.segments.insert(
            segment_id,
            RoadSegment::new(
                segment_id,
                start_id,
                end_id,
                RoadTypeId::new(1),
                RoadGeometry::Straight,
            ),
        );
        network.next_node_id = 4;
        network.next_segment_id = 2;

        let error = check_invariants(&network).expect_err("the 1 mm clearance must be rejected");
        assert!(error.contains("invariant 9"));
    }

    #[test]
    fn independent_oracle_measures_finite_endpoint_distance() {
        let build_network = |near_position| {
            let mut network = RoadNetwork::default();
            let start_id = NodeId::new(1);
            let end_id = NodeId::new(2);
            let near_id = NodeId::new(3);
            let segment_id = SegmentId::new(1);

            let mut start = RoadNode::new(start_id, p(0, 0));
            let mut end = RoadNode::new(end_id, p(20_000, 0));
            start.connect_segment(segment_id);
            end.connect_segment(segment_id);
            network.nodes.insert(start_id, start);
            network.nodes.insert(end_id, end);
            network
                .nodes
                .insert(near_id, RoadNode::new(near_id, near_position));
            network.segments.insert(
                segment_id,
                RoadSegment::new(
                    segment_id,
                    start_id,
                    end_id,
                    RoadTypeId::new(1),
                    RoadGeometry::Straight,
                ),
            );
            network.next_node_id = 4;
            network.next_segment_id = 2;
            network
        };

        assert!(
            check_invariants(&build_network(p(0, 4_000)))
                .expect_err("exactly 4 m from a finite endpoint must fail")
                .contains("invariant 9")
        );
        assert_invariants(&build_network(p(0, 4_001)));
    }

    #[test]
    fn seeded_build_remove_sequences_are_valid_and_reproducible() {
        for seed in [0x5eed_u64, 0xdecafbad_u64, 0x0123_4567_89ab_cdef_u64] {
            let first = run_seeded_sequence(seed, 240);
            let second = run_seeded_sequence(seed, 240);

            assert_eq!(
                first.network, second.network,
                "network differs for seed {seed}"
            );
            assert_eq!(
                first.results, second.results,
                "outcomes differ for seed {seed}"
            );
            assert_eq!(
                first.counts, second.counts,
                "result counts differ for seed {seed}"
            );
            assert_invariants(&first.network);
            assert!(
                first.counts.split_successes > 0,
                "seed {seed} did not execute any road split"
            );

            eprintln!(
                concat!(
                    "road randomized seed={:#x}: success={}, OutOfBounds={}, ",
                    "TooShort={}, Overlapping={}, TooManySplits={}, ",
                    "SegmentNotFound={}, InvalidIntersection={}, StalePlan={}, split_successes={}"
                ),
                seed,
                first.counts.success,
                first.counts.out_of_bounds,
                first.counts.too_short,
                first.counts.overlapping,
                first.counts.too_many_splits,
                first.counts.segment_not_found,
                first.counts.invalid_intersection,
                first.counts.stale_plan,
                first.counts.split_successes
            );
        }
    }

    #[test]
    fn dead_end_first_then_nearby_road_is_rejected_without_mutation() {
        let dead_end_start = p(20_000, 20_000);
        let dead_end_end = p(20_000, 1);
        let proposed_start = p(0, 0);
        let proposed_end = p(40_000, 0);

        // This is a deliberate 1 mm near miss, not an initial geometric intersection.
        assert!(!segments_intersect(
            dead_end_start,
            dead_end_end,
            proposed_start,
            proposed_end
        ));
        assert!(point_within_segment_radius(
            dead_end_end,
            proposed_start,
            proposed_end,
            super::ROAD_SNAP_DISTANCE_MM
        ));

        let mut network = RoadNetwork::default();
        let plan = network
            .plan(crate::road::messages::RoadCommand::BuildStraight {
                id: crate::road::messages::RoadCommandId::new(1),
                start: dead_end_start,
                end: dead_end_end,
                road_type: RoadTypeId::new(1),
            })
            .unwrap();
        network.apply(plan).unwrap();
        assert_invariants(&network);

        let before = network.clone();
        let result = network.plan(crate::road::messages::RoadCommand::BuildStraight {
            id: crate::road::messages::RoadCommandId::new(2),
            start: p(0, 0),
            end: p(40_000, 0),
            road_type: RoadTypeId::new(1),
        });
        assert_eq!(
            result,
            Err(crate::road::messages::RoadError::InvalidIntersection)
        );
        assert_eq!(network, before);
        assert_invariants(&network);
    }
}
