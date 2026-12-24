//! Road domain: authoritative road data, topology, and editing contracts.
//!
//! Road geometry is simulation data. Mesh generation and all other visual projections belong to
//! the game crate's Presentation layer.

use bevy_app::{App, Plugin};

pub mod messages;
pub mod network;
pub mod types;

pub use messages::{RoadCommand, RoadCommandResult, RoadError, RoadOutcome};
pub use network::RoadNetwork;
pub use types::{NodeId, RoadGeometry, RoadNode, RoadSegment, RoadTypeId, SegmentId, WorldPos};

/// Registers road state and the typed command/outcome message buffers.
///
/// PR1 intentionally registers contracts only. Command validation and mutation are implemented
/// by later road-system PRs.
pub(super) struct RoadPlugin;

impl Plugin for RoadPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RoadNetwork>()
            .add_message::<RoadCommand>()
            .add_message::<RoadCommandResult>();
    }
}

#[cfg(test)]
mod tests {
    use bevy_app::App;
    use bevy_ecs::message::Messages;

    use super::{
        RoadCommand, RoadCommandResult, RoadError, RoadNetwork, RoadOutcome, RoadPlugin,
        RoadTypeId, WorldPos,
    };

    #[test]
    fn plugin_registers_network_and_road_messages() {
        let mut app = App::new();
        app.add_plugins(RoadPlugin);

        assert!(app.world().contains_resource::<RoadNetwork>());
        assert!(app.world().contains_resource::<Messages<RoadCommand>>());
        assert!(
            app.world()
                .contains_resource::<Messages<RoadCommandResult>>()
        );
    }

    #[test]
    fn road_message_buffers_start_empty() {
        let mut app = App::new();
        app.add_plugins(RoadPlugin);

        assert_eq!(app.world().resource::<Messages<RoadCommand>>().len(), 0);
        assert_eq!(
            app.world()
                .resource::<Messages<RoadCommandResult>>()
                .len(),
            0
        );

        app.world_mut().write_message(RoadCommand::BuildStraight {
            start: WorldPos::new(0, 0, 0),
            end: WorldPos::new(8_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        app.world_mut().write_message(RoadCommandResult {
            command: RoadCommand::BuildStraight {
                start: WorldPos::new(0, 0, 0),
                end: WorldPos::new(8_000, 0, 0),
                road_type: RoadTypeId::new(1),
            },
            result: Ok(RoadOutcome::default()),
        });

        assert_eq!(app.world().resource::<Messages<RoadCommand>>().len(), 1);
        assert_eq!(
            app.world()
                .resource::<Messages<RoadCommandResult>>()
                .len(),
            1
        );
    }
}
