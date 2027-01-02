//! Stable labels and scheduling for one authoritative simulation tick.
//!
//! Pausing gates only the authoritative Advance phase. FixedUpdate remains alive so command
//! processing and publication can continue while paused. Time<Virtual> must not be paused for this
//! purpose; its relative speed continues to scale the rate of fixed ticks.

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::prelude::{Res, ResMut, Resource};
use bevy_ecs::schedule::{IntoScheduleConfigs, SystemSet};
use bevy_time::{Fixed, Time};

/// Provisional simulation tick rate. The project owner must confirm this value before M1 locks
/// the simulation-time policy; road implementation must not assume 10 Hz is final.
pub const PROVISIONAL_SIMULATION_HZ: f64 = 10.0;

/// Whether authoritative simulation advancement is enabled.
///
/// This resource belongs to bekratos-sim. The game/UI layer may change it, but must not pause
/// Bevy's virtual clock: doing so would stop FixedUpdate and prevent commands from being handled.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct SimulationRunning {
    running: bool,
}

impl SimulationRunning {
    pub(crate) const fn from_running(running: bool) -> Self {
        Self { running }
    }

    pub const fn is_running(&self) -> bool {
        self.running
    }

    pub fn set_running(&mut self, running: bool) {
        self.running = running;
    }
}

impl Default for SimulationRunning {
    fn default() -> Self {
        Self { running: true }
    }
}

/// Authoritative simulation tick count. Unlike Bevy's scheduler clock, this stops while paused.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SimulationClock {
    tick: u64,
}

impl SimulationClock {
    pub(crate) const fn from_tick(tick: u64) -> Self {
        Self { tick }
    }

    pub const fn tick(&self) -> u64 {
        self.tick
    }

    fn advance(&mut self) {
        self.tick = self.tick.saturating_add(1);
    }
}

/// Ordered phases of one fixed simulation tick.
#[derive(SystemSet, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SimulationSet {
    /// Validate and apply requested changes. This phase remains active while paused.
    ApplyCommands,
    /// Advance authoritative domain state. This phase is skipped while paused.
    Advance,
    /// Publish committed outcomes. This phase remains active while paused.
    Publish,
}

pub(crate) struct SchedulePlugin;

impl Plugin for SchedulePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SimulationRunning>()
            .init_resource::<SimulationClock>()
            .insert_resource(Time::<Fixed>::from_hz(PROVISIONAL_SIMULATION_HZ))
            .configure_sets(
                FixedUpdate,
                (
                    SimulationSet::ApplyCommands,
                    SimulationSet::Advance.run_if(simulation_is_running),
                    SimulationSet::Publish,
                )
                    .chain(),
            )
            .add_systems(
                FixedUpdate,
                advance_simulation_clock
                    .after(SimulationSet::ApplyCommands)
                    .before(SimulationSet::Advance)
                    .run_if(simulation_is_running),
            );
    }
}

fn simulation_is_running(running: Res<SimulationRunning>) -> bool {
    running.is_running()
}

fn advance_simulation_clock(mut clock: ResMut<SimulationClock>) {
    clock.advance();
}

#[cfg(test)]
mod tests {
    use bevy_app::{App, FixedUpdate};
    use bevy_ecs::prelude::{Res, ResMut, Resource};
    use bevy_ecs::schedule::{IntoScheduleConfigs, LogLevel, ScheduleBuildSettings};

    use super::{SchedulePlugin, SimulationClock, SimulationRunning, SimulationSet};

    #[derive(Resource, Default)]
    struct PhaseCounts {
        apply_commands: u32,
        advance: u32,
        publish: u32,
    }

    fn count_apply_commands(mut counts: ResMut<PhaseCounts>) {
        counts.apply_commands += 1;
    }

    fn count_advance(mut counts: ResMut<PhaseCounts>) {
        counts.advance += 1;
    }

    fn count_publish(mut counts: ResMut<PhaseCounts>) {
        counts.publish += 1;
    }

    #[derive(Resource, Default)]
    struct ObservedTick(Option<u64>);

    fn observe_simulation_clock(clock: Res<SimulationClock>, mut observed: ResMut<ObservedTick>) {
        observed.0 = Some(clock.tick());
    }

    #[test]
    fn simulation_clock_is_advanced_before_advance_without_ambiguity() {
        let mut app = App::new();
        app.add_plugins(SchedulePlugin);
        app.edit_schedule(FixedUpdate, |schedule| {
            schedule.set_build_settings(ScheduleBuildSettings {
                ambiguity_detection: LogLevel::Error,
                ..ScheduleBuildSettings::default()
            });
        });
        app.init_resource::<ObservedTick>();
        app.add_systems(
            FixedUpdate,
            observe_simulation_clock.in_set(SimulationSet::Advance),
        );

        app.world_mut().run_schedule(FixedUpdate);

        assert_eq!(
            app.world().resource::<ObservedTick>().0,
            Some(1),
            "Advance systems must observe the tick incremented before their set"
        );
    }

    #[test]
    fn pause_skips_advance_but_keeps_command_and_publish_phases_alive() {
        let mut app = App::new();
        app.add_plugins(SchedulePlugin);
        app.init_resource::<PhaseCounts>();
        app.add_systems(
            FixedUpdate,
            (
                count_apply_commands.in_set(SimulationSet::ApplyCommands),
                count_advance.in_set(SimulationSet::Advance),
                count_publish.in_set(SimulationSet::Publish),
            ),
        );

        app.world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(false);
        app.world_mut().run_schedule(FixedUpdate);

        let counts = app.world().resource::<PhaseCounts>();
        assert_eq!(counts.apply_commands, 1);
        assert_eq!(counts.advance, 0);
        assert_eq!(counts.publish, 1);
        assert_eq!(app.world().resource::<SimulationClock>().tick(), 0);

        app.world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(true);
        app.world_mut().run_schedule(FixedUpdate);

        let counts = app.world().resource::<PhaseCounts>();
        assert_eq!(counts.apply_commands, 2);
        assert_eq!(counts.advance, 1);
        assert_eq!(counts.publish, 2);
        assert_eq!(app.world().resource::<SimulationClock>().tick(), 1);
    }
}
