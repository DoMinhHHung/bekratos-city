//! Deterministic, read-only access to the authoritative road network.

use std::collections::{BTreeMap, BTreeSet};

use bevy_ecs::prelude::Resource;
use serde::{Deserialize, Serialize};

use super::types::{NodeId, RoadNode, RoadSegment, SegmentId, WorldPos};

/// Authoritative road topology. All collections and ID allocation state stay private.
///
/// Adjacency is stored on each node as an ordered set of incident segment IDs and exposed through
/// the read-only `adjacency` iterator.
#[derive(Debug, Clone, PartialEq, Eq, Resource)]
pub struct RoadNetwork {
    // Visible only within the road domain so its planner can prepare atomic upserts.
    pub(super) nodes: BTreeMap<NodeId, RoadNode>,
    pub(super) segments: BTreeMap<SegmentId, RoadSegment>,
    pub(super) next_node_id: u64,
    pub(super) next_segment_id: u64,
    pub(super) revision: u64,
}

impl Default for RoadNetwork {
    fn default() -> Self {
        Self {
            nodes: BTreeMap::new(),
            segments: BTreeMap::new(),
            next_node_id: 1,
            next_segment_id: 1,
            revision: 0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoadSnapshot {
    next_node_id: u64,
    next_segment_id: u64,
    revision: u64,
    nodes: Vec<RoadNodeSnapshot>,
    segments: Vec<RoadSegmentSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoadNodeSnapshot {
    id: u64,
    position: WorldPosSnapshot,
    incident_segments: Vec<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorldPosSnapshot {
    x: i64,
    y: i64,
    z: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoadSegmentSnapshot {
    id: u64,
    start_node: u64,
    end_node: u64,
    road_type: u32,
    geometry: PersistedRoadGeometry,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
enum PersistedRoadGeometry {
    Straight,
}

impl RoadNetwork {
    pub(crate) fn persistence_snapshot(&self) -> RoadSnapshot {
        RoadSnapshot {
            next_node_id: self.next_node_id,
            next_segment_id: self.next_segment_id,
            revision: self.revision,
            nodes: self
                .nodes
                .values()
                .map(|node| RoadNodeSnapshot {
                    id: node.id().get(),
                    position: WorldPosSnapshot {
                        x: node.position().x,
                        y: node.position().y,
                        z: node.position().z,
                    },
                    incident_segments: node
                        .incident_segments()
                        .iter()
                        .map(|segment| segment.get())
                        .collect(),
                })
                .collect(),
            segments: self
                .segments
                .values()
                .map(|segment| RoadSegmentSnapshot {
                    id: segment.id().get(),
                    start_node: segment.start_node().get(),
                    end_node: segment.end_node().get(),
                    road_type: segment.road_type().get(),
                    geometry: PersistedRoadGeometry::Straight,
                })
                .collect(),
        }
    }

    pub(crate) fn from_persistence_snapshot(snapshot: RoadSnapshot) -> Result<Self, String> {
        use super::types::{
            ROAD_MIN_SEGMENT_LENGTH_MM, ROAD_WORLD_BOUND_MM, RoadGeometry, RoadNode, RoadSegment,
            RoadTypeId,
        };

        if snapshot.next_node_id == 0 || snapshot.next_segment_id == 0 {
            return Err("road ID allocators must be non-zero".to_owned());
        }

        let mut nodes = BTreeMap::new();
        let mut persisted_incidence = BTreeMap::new();
        let mut positions = BTreeSet::new();
        let mut maximum_node_id = 0_u64;
        for record in snapshot.nodes {
            if record.id == 0 || record.id >= snapshot.next_node_id {
                return Err(format!("invalid road node ID {}", record.id));
            }
            let position = WorldPos::new(record.position.x, record.position.y, record.position.z);
            if position.y != 0
                || !(-ROAD_WORLD_BOUND_MM..=ROAD_WORLD_BOUND_MM).contains(&position.x)
                || !(-ROAD_WORLD_BOUND_MM..=ROAD_WORLD_BOUND_MM).contains(&position.z)
            {
                return Err(format!("road node {} has an invalid position", record.id));
            }
            if !positions.insert((position.x, position.y, position.z)) {
                return Err("road nodes contain duplicate positions".to_owned());
            }
            let incident = record
                .incident_segments
                .iter()
                .copied()
                .collect::<BTreeSet<_>>();
            if incident.len() != record.incident_segments.len() {
                return Err(format!(
                    "road node {} contains duplicate incident segment IDs",
                    record.id
                ));
            }
            let id = NodeId::new(record.id);
            if nodes.insert(id, RoadNode::new(id, position)).is_some() {
                return Err(format!("duplicate road node ID {}", record.id));
            }
            persisted_incidence.insert(record.id, incident);
            maximum_node_id = maximum_node_id.max(record.id);
        }

        if snapshot.next_node_id <= maximum_node_id {
            return Err("next node ID must exceed all allocated node IDs".to_owned());
        }

        let mut segments = BTreeMap::new();
        let mut expected_incidence = BTreeMap::<u64, BTreeSet<u64>>::new();
        let mut endpoint_pairs = BTreeSet::new();
        let mut maximum_segment_id = 0_u64;
        for record in snapshot.segments {
            if record.id == 0 || record.id >= snapshot.next_segment_id {
                return Err(format!("invalid road segment ID {}", record.id));
            }
            if record.start_node == record.end_node {
                return Err(format!("road segment {} is a self-loop", record.id));
            }
            if !nodes.contains_key(&NodeId::new(record.start_node))
                || !nodes.contains_key(&NodeId::new(record.end_node))
            {
                return Err(format!(
                    "road segment {} references a missing endpoint",
                    record.id
                ));
            }
            if !(1..=29).contains(&record.road_type) {
                return Err(format!(
                    "road segment {} has unknown road type {}",
                    record.id, record.road_type
                ));
            }
            let (start, end) = match record.geometry {
                PersistedRoadGeometry::Straight => (
                    nodes[&NodeId::new(record.start_node)].position(),
                    nodes[&NodeId::new(record.end_node)].position(),
                ),
            };
            let dx = i128::from(end.x) - i128::from(start.x);
            let dz = i128::from(end.z) - i128::from(start.z);
            let length_squared = u64::try_from(dx * dx + dz * dz)
                .map_err(|_| format!("road segment {} length is out of range", record.id))?;
            if integer_sqrt(length_squared) < ROAD_MIN_SEGMENT_LENGTH_MM as u64 {
                return Err(format!(
                    "road segment {} is shorter than the minimum",
                    record.id
                ));
            }

            let pair = if record.start_node < record.end_node {
                (record.start_node, record.end_node)
            } else {
                (record.end_node, record.start_node)
            };
            if !endpoint_pairs.insert(pair) {
                return Err("road network contains duplicate endpoint pairs".to_owned());
            }

            let start_id = NodeId::new(record.start_node);
            let end_id = NodeId::new(record.end_node);
            let segment_id = SegmentId::new(record.id);
            let segment = RoadSegment::new(
                segment_id,
                start_id,
                end_id,
                RoadTypeId::new(record.road_type),
                RoadGeometry::Straight,
            );
            if segments.insert(segment_id, segment).is_some() {
                return Err(format!("duplicate road segment ID {}", record.id));
            }
            expected_incidence
                .entry(record.start_node)
                .or_default()
                .insert(record.id);
            expected_incidence
                .entry(record.end_node)
                .or_default()
                .insert(record.id);
            maximum_segment_id = maximum_segment_id.max(record.id);
        }

        if snapshot.next_segment_id <= maximum_segment_id {
            return Err("next segment ID must exceed all allocated segment IDs".to_owned());
        }
        if nodes
            .values()
            .any(|node| node.incident_segments().is_empty())
        {
            return Err("road network contains an isolated node".to_owned());
        }

        for node_id in nodes.keys() {
            let expected = expected_incidence
                .get(&node_id.get())
                .cloned()
                .unwrap_or_default();
            let persisted = persisted_incidence
                .get(&node_id.get())
                .cloned()
                .unwrap_or_default();
            if expected != persisted {
                return Err(format!(
                    "road node {} incident segments do not match road topology",
                    node_id.get()
                ));
            }
        }
        if persisted_incidence.len() != nodes.len() {
            return Err("road node incidence records are incomplete".to_owned());
        }

        let mut network = Self {
            nodes,
            segments,
            next_node_id: snapshot.next_node_id,
            next_segment_id: snapshot.next_segment_id,
            revision: snapshot.revision,
        };
        for segment in network.segments.values() {
            network
                .nodes
                .get_mut(&segment.start_node())
                .expect("segment start node was validated")
                .connect_segment(segment.id());
            network
                .nodes
                .get_mut(&segment.end_node())
                .expect("segment end node was validated")
                .connect_segment(segment.id());
        }
        Ok(network)
    }

    /// Iterates over nodes in ascending NodeId order.
    pub fn nodes(&self) -> impl Iterator<Item = &RoadNode> {
        self.nodes.values()
    }

    /// Iterates over segments in ascending SegmentId order.
    pub fn segments(&self) -> impl Iterator<Item = &RoadSegment> {
        self.segments.values()
    }

    /// Iterates over each node's incident segments in ascending NodeId order.
    pub fn adjacency(&self) -> impl Iterator<Item = (NodeId, &BTreeSet<SegmentId>)> {
        self.nodes
            .iter()
            .map(|(node_id, node)| (*node_id, node.incident_segments()))
    }

    pub fn node(&self, id: NodeId) -> Option<&RoadNode> {
        self.nodes.get(&id)
    }

    pub fn segment(&self, id: SegmentId) -> Option<&RoadSegment> {
        self.segments.get(&id)
    }

    pub const fn revision(&self) -> u64 {
        self.revision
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

#[cfg(test)]
mod tests {
    use super::RoadNetwork;

    #[test]
    fn new_network_has_empty_ordered_accessors() {
        let network = RoadNetwork::default();

        assert_eq!(network.nodes().count(), 0);
        assert_eq!(network.segments().count(), 0);
        assert_eq!(network.adjacency().count(), 0);
        assert_eq!(network.revision(), 0);
    }
}
