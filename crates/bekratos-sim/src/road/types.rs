//! Authoritative integer-millimetre road data types.
//!
//! These types live in the simulation crate. Presentation converts positions to floating point
//! only when projecting the authoritative road state into render data.

use std::collections::BTreeSet;

/// Maximum absolute horizontal world coordinate in millimetres (±16 km).
pub const ROAD_WORLD_BOUND_MM: i64 = 16_000_000;
/// Horizontal endpoint snap radius in millimetres (4 m).
pub const ROAD_SNAP_DISTANCE_MM: i64 = 4_000;
/// Minimum accepted straight segment length in millimetres (8 m).
pub const ROAD_MIN_SEGMENT_LENGTH_MM: i64 = 8_000;
/// Maximum number of unique split points accepted for one command.
pub const ROAD_MAX_SPLITS_PER_COMMAND: usize = 32;

/// World position in millimetres. The y-axis is height; M1 accepts only y = 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorldPos {
    pub x: i64,
    pub y: i64,
    pub z: i64,
}

impl WorldPos {
    pub const fn new(x: i64, y: i64, z: i64) -> Self {
        Self { x, y, z }
    }
}

/// Stable identifier for a road node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(u64);

impl NodeId {
    // Used by road-network ID allocation in the upcoming implementation PR.
    #[allow(dead_code)]
    pub(super) const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Stable identifier for a road segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SegmentId(u64);

impl SegmentId {
    // Used by road-network ID allocation in the upcoming implementation PR.
    #[allow(dead_code)]
    pub(super) const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Opaque identifier for the road type assigned to a segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoadTypeId(u32);

impl RoadTypeId {
    pub const fn new(value: u32) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Authoritative geometry representation. M1 supports straight segments only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadGeometry {
    Straight,
}

/// A topological road endpoint or junction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoadNode {
    id: NodeId,
    position: WorldPos,
    incident_segments: BTreeSet<SegmentId>,
}

impl RoadNode {
    pub fn new(id: NodeId, position: WorldPos) -> Self {
        Self {
            id,
            position,
            incident_segments: BTreeSet::new(),
        }
    }

    pub const fn id(&self) -> NodeId {
        self.id
    }

    pub const fn position(&self) -> WorldPos {
        self.position
    }

    pub fn incident_segments(&self) -> &BTreeSet<SegmentId> {
        &self.incident_segments
    }

    // Used by road-network mutation in the upcoming road implementation PR.
    #[allow(dead_code)]
    pub(super) fn connect_segment(&mut self, segment_id: SegmentId) {
        self.incident_segments.insert(segment_id);
    }

    // Used by road-network mutation in the upcoming road implementation PR.
    #[allow(dead_code)]
    pub(super) fn disconnect_segment(&mut self, segment_id: SegmentId) {
        self.incident_segments.remove(&segment_id);
    }
}

/// A road edge between two nodes, with stable stored endpoint orientation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoadSegment {
    id: SegmentId,
    start_node: NodeId,
    end_node: NodeId,
    road_type: RoadTypeId,
    geometry: RoadGeometry,
}

impl RoadSegment {
    pub const fn new(
        id: SegmentId,
        start_node: NodeId,
        end_node: NodeId,
        road_type: RoadTypeId,
        geometry: RoadGeometry,
    ) -> Self {
        Self {
            id,
            start_node,
            end_node,
            road_type,
            geometry,
        }
    }

    pub const fn id(&self) -> SegmentId {
        self.id
    }

    pub const fn start_node(&self) -> NodeId {
        self.start_node
    }

    pub const fn end_node(&self) -> NodeId {
        self.end_node
    }

    pub const fn road_type(&self) -> RoadTypeId {
        self.road_type
    }

    pub const fn geometry(&self) -> RoadGeometry {
        self.geometry
    }
}


#[cfg(test)]
mod tests {
    use super::{NodeId, RoadGeometry, RoadNode, RoadSegment, RoadTypeId, SegmentId, WorldPos};

    #[test]
    fn id_getters_return_their_numeric_values() {
        assert_eq!(NodeId::new(17).get(), 17);
        assert_eq!(SegmentId::new(29).get(), 29);
    }

    #[test]
    fn incident_segments_are_unique_and_sorted() {
        let mut node = RoadNode::new(NodeId::new(1), WorldPos::new(0, 0, 0));
        let first = SegmentId::new(1);
        let second = SegmentId::new(2);
        let third = SegmentId::new(3);

        node.connect_segment(third);
        node.connect_segment(first);
        node.connect_segment(second);
        node.connect_segment(first);

        assert_eq!(
            node.incident_segments().iter().copied().collect::<Vec<_>>(),
            vec![first, second, third]
        );

        node.disconnect_segment(second);
        node.disconnect_segment(second);

        assert_eq!(
            node.incident_segments().iter().copied().collect::<Vec<_>>(),
            vec![first, third]
        );
    }

    #[test]
    fn road_segment_getters_return_stored_values() {
        let id = SegmentId::new(7);
        let start = NodeId::new(3);
        let end = NodeId::new(4);
        let road_type = RoadTypeId::new(11);
        let segment = RoadSegment::new(id, start, end, road_type, RoadGeometry::Straight);

        assert_eq!(segment.id(), id);
        assert_eq!(segment.start_node(), start);
        assert_eq!(segment.end_node(), end);
        assert_eq!(segment.road_type(), road_type);
        assert_eq!(segment.geometry(), RoadGeometry::Straight);
    }
}
