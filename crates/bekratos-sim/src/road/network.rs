//! Deterministic, read-only access to the authoritative road network.

use std::collections::{BTreeMap, BTreeSet};

use bevy_ecs::prelude::Resource;

use super::types::{NodeId, RoadNode, RoadSegment, SegmentId};

/// Authoritative road topology. All collections and ID allocation state stay private.
///
/// Adjacency is stored on each node as an ordered set of incident segment IDs and exposed through
/// the read-only `adjacency` iterator.
#[derive(Debug, Clone, PartialEq, Eq, Resource)]
pub struct RoadNetwork {
    nodes: BTreeMap<NodeId, RoadNode>,
    segments: BTreeMap<SegmentId, RoadSegment>,
    #[allow(dead_code)] // ID allocation is introduced with the PR that implements road edits.
    next_node_id: u64,
    #[allow(dead_code)] // ID allocation is introduced with the PR that implements road edits.
    next_segment_id: u64,
    revision: u64,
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

impl RoadNetwork {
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
