//! Typed messages crossing the road simulation boundary.

use bevy_ecs::prelude::Message;

use super::types::{NodeId, RoadTypeId, SegmentId, WorldPos};

/// Requests a road-domain change. This message is registered in PR1; its consumer is added later.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadCommand {
    BuildStraight {
        start: WorldPos,
        end: WorldPos,
        road_type: RoadTypeId,
    },
    RemoveSegment {
        segment_id: SegmentId,
    },
}

/// Describes state changes committed by a successfully applied road command.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoadOutcome {
    pub created_nodes: Vec<NodeId>,
    pub created_segments: Vec<SegmentId>,
    pub updated_segments: Vec<SegmentId>,
    pub removed_segments: Vec<SegmentId>,
    pub removed_nodes: Vec<NodeId>,
}

/// Typed validation and application failures for road commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadError {
    OutOfBounds,
    TooShort,
    Overlapping,
    TooManySplits,
    SegmentNotFound,
    InvalidIntersection,
    StalePlan,
}


/// The single result associated with one consumed road command.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct RoadCommandResult {
    pub command: RoadCommand,
    pub result: Result<RoadOutcome, RoadError>,
}
