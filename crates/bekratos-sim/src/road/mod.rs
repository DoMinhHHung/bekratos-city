//! Road domain: authoritative road data, topology, and editing contracts.
//!
//! Road geometry is simulation data. Mesh generation and all other visual projections belong to
//! the game crate's Presentation layer.

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::message::Messages;
use bevy_ecs::prelude::ResMut;
use bevy_ecs::schedule::IntoScheduleConfigs;

mod geometry;
#[cfg(test)]
mod invariant_tests;
pub mod messages;
pub mod network;
pub mod plan;
pub mod types;

pub use messages::{RoadCommand, RoadCommandId, RoadCommandResult, RoadError, RoadOutcome};
pub use network::RoadNetwork;
pub use plan::RoadPlan;
pub use types::{NodeId, RoadGeometry, RoadNode, RoadSegment, RoadTypeId, SegmentId, WorldPos};

/// Registers road state, command/result messages, and the authoritative command boundary.
pub(super) struct RoadPlugin;

impl Plugin for RoadPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RoadNetwork>()
            // Command messages are aged by fixed ticks, not render frames, so they survive
            // arbitrary frames in which the fixed schedule does not run.
            .init_resource::<Messages<RoadCommand>>()
            .add_message::<RoadCommandResult>()
            .add_systems(
                FixedUpdate,
                (
                    plan::process_road_commands,
                    update_road_command_messages.after(plan::process_road_commands),
                )
                    .in_set(crate::schedule::SimulationSet::ApplyCommands),
            );
    }
}

fn update_road_command_messages(mut messages: ResMut<Messages<RoadCommand>>) {
    messages.update();
}

#[cfg(test)]
mod tests {
    use bevy_app::{App, FixedUpdate};
    use bevy_ecs::message::Messages;
    use bevy_ecs::prelude::{MessageReader, MessageWriter, ResMut, Resource};
    use bevy_time::{TimePlugin, TimeUpdateStrategy};
    use std::time::Duration;

    use crate::schedule::{SimulationClock, SimulationRunning};

    use super::{
        NodeId, RoadCommand, RoadCommandId, RoadCommandResult, RoadNetwork, RoadOutcome,
        RoadPlugin, RoadTypeId, SegmentId, WorldPos,
    };
    use crate::SimulationPlugin;

    #[test]
    fn simulation_plugin_installs_roads_without_presentation_plugins() {
        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);

        assert!(app.world().contains_resource::<RoadNetwork>());
    }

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
    fn command_reader_runs_inside_apply_commands_even_when_paused() {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        app.world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(false);
        app.world_mut()
            .write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(1),
                start: WorldPos::new(0, 0, 0),
                end: WorldPos::new(8_000, 0, 0),
                road_type: RoadTypeId::new(1),
            })
            .expect("road command buffer is initialized");

        app.world_mut().run_schedule(FixedUpdate);

        let network = app.world().resource::<RoadNetwork>();
        assert_eq!(network.nodes().count(), 2);
        assert_eq!(network.segments().count(), 1);
        super::invariant_tests::assert_invariants(network);
        assert_eq!(app.world().resource::<SimulationClock>().tick(), 0);

        let results = app.world().resource::<Messages<RoadCommandResult>>();
        assert_eq!(results.len(), 1);
        assert_eq!(
            results
                .iter_current_update_messages()
                .next()
                .unwrap()
                .command_id
                .get(),
            1
        );
        assert!(
            results
                .iter_current_update_messages()
                .next()
                .unwrap()
                .result
                .is_ok()
        );
    }

    #[derive(Resource, Default)]
    struct CapturedResults(Vec<RoadCommandResult>);

    fn write_commands_once(
        mut writer: MessageWriter<RoadCommand>,
        mut sent: bevy_ecs::prelude::Local<bool>,
    ) {
        if *sent {
            return;
        }
        *sent = true;
        writer.write(RoadCommand::BuildStraight {
            id: RoadCommandId::new(11),
            start: WorldPos::new(0, 0, 0),
            end: WorldPos::new(8_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        writer.write(RoadCommand::BuildStraight {
            id: RoadCommandId::new(12),
            start: WorldPos::new(8_000, 0, 0),
            end: WorldPos::new(16_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        writer.write(RoadCommand::BuildStraight {
            id: RoadCommandId::new(13),
            start: WorldPos::new(8_000, 0, 0),
            end: WorldPos::new(16_000, 0, 0),
            road_type: RoadTypeId::new(1),
        });
        writer.write(RoadCommand::RemoveSegment {
            id: RoadCommandId::new(14),
            segment_id: SegmentId::new(1),
        });
    }

    fn capture_results(
        mut reader: MessageReader<RoadCommandResult>,
        mut captured: ResMut<CapturedResults>,
    ) {
        captured.0.extend(reader.read().cloned());
    }

    #[test]
    fn commands_written_in_update_survive_frames_without_fixed_ticks() {
        let mut app = App::new();
        app.add_plugins((TimePlugin, SimulationPlugin));
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
            10,
        )));
        app.init_resource::<CapturedResults>();
        app.add_systems(bevy_app::Update, (write_commands_once, capture_results));

        for _ in 0..5 {
            app.update();
        }
        assert_eq!(app.world().resource::<SimulationClock>().tick(), 0);
        assert!(app.world().resource::<CapturedResults>().0.is_empty());

        for _ in 0..20 {
            if app.world().resource::<SimulationClock>().tick() > 0 {
                break;
            }
            app.update();
        }

        assert_eq!(app.world().resource::<SimulationClock>().tick(), 1);
        let captured = &app.world().resource::<CapturedResults>().0;
        assert_eq!(captured.len(), 4);
        assert_eq!(captured[0].command_id.get(), 11);
        assert_eq!(captured[1].command_id.get(), 12);
        assert_eq!(captured[2].command_id.get(), 13);
        assert_eq!(captured[3].command_id.get(), 14);
        assert!(captured[0].result.is_ok());
        assert!(captured[1].result.is_ok());
        assert_eq!(captured[2].result, Err(super::RoadError::Overlapping));
        assert_eq!(
            captured[3].result,
            Ok(RoadOutcome {
                removed_segments: vec![SegmentId::new(1)],
                removed_nodes: vec![NodeId::new(1)],
                ..RoadOutcome::default()
            })
        );

        let network = app.world().resource::<RoadNetwork>();
        assert_eq!(network.nodes().count(), 2);
        assert_eq!(network.segments().count(), 1);
        super::invariant_tests::assert_invariants(network);
    }

    #[test]
    fn equal_command_payloads_keep_their_distinct_result_ids() {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        let command = |id| RoadCommand::BuildStraight {
            id: RoadCommandId::new(id),
            start: WorldPos::new(0, 0, 0),
            end: WorldPos::new(8_000, 0, 0),
            road_type: RoadTypeId::new(1),
        };
        app.world_mut()
            .write_message(command(77))
            .expect("road command buffer is initialized");
        app.world_mut()
            .write_message(command(78))
            .expect("road command buffer is initialized");
        app.world_mut().run_schedule(FixedUpdate);

        let results = app.world().resource::<Messages<RoadCommandResult>>();
        let collected: Vec<_> = results.iter_current_update_messages().collect();
        assert_eq!(collected.len(), 2);
        assert_eq!(collected[0].command_id.get(), 77);
        assert_eq!(
            collected[0].result,
            Ok(RoadOutcome {
                created_nodes: vec![super::NodeId::new(1), super::NodeId::new(2)],
                created_segments: vec![super::SegmentId::new(1)],
                ..RoadOutcome::default()
            })
        );
        assert_eq!(collected[1].command_id.get(), 78);
        assert_eq!(collected[1].result, Err(super::RoadError::Overlapping));
        super::invariant_tests::assert_invariants(app.world().resource::<RoadNetwork>());
    }
}
