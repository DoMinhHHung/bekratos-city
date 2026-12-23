//! Authoritative integer-millimetre road data types.
//!
//! These types live in the simulation crate. Presentation converts positions to floating point
//! only when projecting the authoritative road state into render data.

use std::collections::BTreeSet;

/// Maximum absolute horizontal world coordinate in millimetres (±16 km).
pub const MAP_LIMIT_MM: i32 = 16_000_000;
/// Horizontal endpoint snap radius in millimetres (4 m).
pub const SNAP_RADIUS_MM: i32 = 4_000;
/// Minimum accepted straight segment length in millimetres (8 m).
pub const MIN_SEGMENT_LENGTH_MM: u32 = 8_000;
/// Maximum number of unique split points accepted for one command.
pub const MAX_SPLITS_PER_COMMAND: u32 = 32;

/// Canonical design-document name for the world bound.
pub const ROAD_WORLD_BOUND_MM: i64 = i64::from(MAP_LIMIT_MM);
/// Canonical design-document name for the snap radius.
pub const ROAD_SNAP_DISTANCE_MM: i64 = i64::from(SNAP_RADIUS_MM);
/// Canonical design-document name for the minimum segment length.
pub const ROAD_MIN_SEGMENT_LENGTH_MM: i64 = MIN_SEGMENT_LENGTH_MM as i64;
/// Canonical design-document name for the split limit.
pub const ROAD_MAX_SPLITS_PER_COMMAND: usize = MAX_SPLITS_PER_COMMAND as usize;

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
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Stable identifier for a road segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SegmentId(u64);

impl SegmentId {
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
