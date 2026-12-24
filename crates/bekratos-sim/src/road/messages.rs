//! Typed messages crossing the road simulation boundary.

use bevy_ecs::prelude::Message;

use super::types::{NodeId, RoadTypeId, SegmentId, WorldPos};

/// Caller-assigned identifier used to correlate one road command with its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RoadCommandId(u64);

impl RoadCommandId {
    /// Creates a caller-assigned correlation identifier.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Returns the numeric identifier value.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// Requests a road-domain change. Each command carries a caller-assigned correlation ID.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoadCommand {
    BuildStraight {
        id: RoadCommandId,
        start: WorldPos,
        end: WorldPos,
        road_type: RoadTypeId,
    },
    RemoveSegment {
        id: RoadCommandId,
        segment_id: SegmentId,
    },
}

impl RoadCommand {
    /// Returns the caller-assigned correlation identifier for this command.
    pub const fn id(self) -> RoadCommandId {
        match self {
            Self::BuildStraight { id, .. } | Self::RemoveSegment { id, .. } => id,
        }
    }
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
    pub command_id: RoadCommandId,
    pub result: Result<RoadOutcome, RoadError>,
}

#[cfg(test)]
mod tests {
    use super::super::types::SegmentId;
    use super::{RoadCommand, RoadCommandId, RoadCommandResult, RoadError, RoadOutcome};

    #[test]
    fn identical_command_payloads_are_correlated_by_command_id() {
        let segment_id = SegmentId::new(7);
        let first = RoadCommand::RemoveSegment {
            id: RoadCommandId::new(101),
            segment_id,
        };
        let second = RoadCommand::RemoveSegment {
            id: RoadCommandId::new(102),
            segment_id,
        };

        assert_eq!(first.id().get(), 101);
        assert_eq!(second.id().get(), 102);

        let first_result = RoadCommandResult {
            command_id: first.id(),
            result: Ok(RoadOutcome::default()),
        };
        let second_result = RoadCommandResult {
            command_id: second.id(),
            result: Err(RoadError::SegmentNotFound),
        };

        // Intentionally reverse result order: the ID, not FIFO position, identifies each reply.
        let results = [second_result, first_result];
        let first_reply = results
            .iter()
            .find(|result| result.command_id == first.id())
            .expect("first command result must be present");
        let second_reply = results
            .iter()
            .find(|result| result.command_id == second.id())
            .expect("second command result must be present");

        assert_eq!(first_reply.result, Ok(RoadOutcome::default()));
        assert_eq!(second_reply.result, Err(RoadError::SegmentNotFound));
    }
}
