# Architecture

## Goals

Bekratos City uses a data-oriented, plugin-based Bevy architecture. The design keeps authoritative
city simulation separate from the systems that draw the world or present player controls. This
initial structure is intentionally a skeleton: it establishes ownership boundaries without
introducing game rules prematurely.

## Layer model

### Core

The `src/core` directory contains shared application foundations: game-time controls (pause and
speed), save/load boundaries, and cross-system communication contracts. It does not own world
coordinates, tiles, chunks, or map primitives. M2 will introduce tile/chunk data inside
`bekratos-sim`. Fixed-tick timing and ordered simulation phases are owned by `bekratos-sim`; Core
does not install or order the simulation schedule.

Road-domain coordinates are not general Core map primitives: `WorldPos`, road IDs, road commands,
command results, outcome payloads, and road validation errors belong to `bekratos-sim`. They must not be defined in
the game crate's `src/core`, UI, or presentation modules.

### Simulation

The authoritative simulation lives in the independent `bekratos-sim` crate at
`crates/bekratos-sim`. The game library re-exports it as `bekratos_city::simulation` to keep a
stable integration path. This crate owns domain data, validation, deterministic state transitions,
and consequences of player or AI commands.

For roads, that ownership includes `WorldPos`, `NodeId`, `SegmentId`, `RoadTypeId`,
`RoadCommandId`, `RoadGeometry`, `RoadNode`, `RoadSegment`, `RoadNetwork`,
`RoadCommand`, `RoadCommandResult`, `RoadOutcome`, and `RoadError`. The canonical M1a contract is documented in
[Road System — M1a](design/road-system-m1a.md).

The simulation crate may depend on Bevy's `bevy_app`, `bevy_ecs`, and `bevy_time` foundations,
plus the explicitly approved data-format dependencies `serde` (derive) and `ron` 0.12 for the
versioned building catalog. It must not depend on the Bevy umbrella crate, rendering, windowing,
presentation, or UI crates. No other simulation dependency is permitted without an architecture
update approved by the owning milestone.

### Presentation

The `src/presentation` directory reads authoritative simulation state and committed outcomes,
then builds render-facing entities, meshes, materials, animations, and transient effects.
Presentation is a projection of authoritative data. A visual entity may be rebuilt or discarded
without changing the simulated city.

For roads, Presentation reads the current `RoadNetwork` and projects it into render entities. It
reconciles the complete state by stable `SegmentId` and `NodeId` identity whenever the network
revision changes. It must be possible to rebuild the same visual state from an empty presentation
world; `RoadOutcome` is not an authoritative source for mesh synchronization. Presentation must
not create, split, delete, or otherwise mutate road topology.

### UI

The `src/ui` directory owns HUD elements, editing tools, and information panels. UI translates
player input into explicit intents or typed simulation commands and displays published state and
outcomes. It must not directly mutate authoritative simulation data.

For road editing, the UI/Road Tool reads `RoadNetwork` to preview a proposed action through
`RoadNetwork::plan`, translates mouse input into a `WorldPos`, and submits a `RoadCommand` with a
caller-assigned `RoadCommandId`. The caller matches its response by `RoadCommandResult.command_id`,
never by FIFO position or message order. UI systems must not request `ResMut<RoadNetwork>`; they do
not own road topology, validation, or state mutation.

### Data assets

The `assets` directory holds versioned, data-driven definitions for buildings, roads, services,
utilities, and future content. The schema, loader, validation policy, and migration rules must be
agreed by the owning milestone before production data is added.

## Road command and state ownership

The road system follows the same strict boundary as every other authoritative simulation domain:

1. **Simulation is the source of truth.** `RoadNetwork` and all road topology/identity live in
   `bekratos-sim`.
2. **UI sends commands only.** UI converts player input to `RoadCommand`; it never writes nodes,
   segments, adjacency sets, or ID allocators.
3. **Simulation plans and applies.** `RoadNetwork::plan` is a public, read-only operation that
   validates a command against the current immutable network. `RoadNetwork::apply` is
   `pub(crate)`, so application/UI code cannot mutate topology through `ResMut<RoadNetwork>`.
   Apply checks `base_revision` first; after that check succeeds, no fallible validation or geometry
   work remains. A rejected or stale plan leaves the network unchanged.
4. **One correlated result per command.** Each consumed `RoadCommand` produces exactly one
   `RoadCommandResult` carrying the same `command_id` and either `Ok(RoadOutcome)` or
   `Err(RoadError)`. Callers correlate requests and responses only by `RoadCommandId`; FIFO
   processing order is not a response-correlation contract. A rejected command leaves the
   complete `RoadNetwork` unchanged.
5. **Presentation reads outcomes and state.** Presentation reads committed `RoadCommandResult`
   messages and read-only road state to project meshes. `RoadOutcome` is only the success payload,
   not a separate message. Presentation does not decide whether an edit is valid.
6. **Headless behavior is complete behavior.** M1a's road construction, removal, node snapping,
   segment splitting, crossing resolution, and validation are complete in `bekratos-sim` and are
   covered by simulation tests without a window or renderer. M1b adds only the read-only visual
   projection and UI command adapter documented in [Road Presentation + Tool — M1b](design/road-presentation-m1b.md).

The road command boundary is independent of simulation advancement. The simulation-owned
`SimulationRunning` resource gates `SimulationSet::Advance` and the clock-update system;
`ApplyCommands` and `Publish` remain active while paused. The `advance_simulation_clock` system runs after
`SimulationSet::ApplyCommands` and before `SimulationSet::Advance`, and only when
`SimulationRunning == true`. Systems in `Advance` therefore observe the tick already incremented
for that fixed frame; the clock does not progress while paused.

Do not pause `Time<Virtual>` to implement the game pause: Bevy's `FixedUpdate` schedule follows
virtual time, and pausing that clock stops the entire fixed schedule, including command processing.
The game/UI layer writes `SimulationRunning` instead. Speed controls continue to use
`Time<Virtual>::set_relative_speed` (for example 2x or 3x), which scales fixed-tick frequency
without disabling the command boundary.

See [M1a acceptance criteria](MILESTONES.md#m1a--road-simulation-headless) and the full
[Road System — M1a design](design/road-system-m1a.md).

## Core principles

- **Data-Oriented Design:** represent large populations and repeated world objects with compact
  components/resources and systems operating over batches; avoid deeply nested per-entity object
  graphs.
- **Plugin-based architecture:** each domain or presentation feature owns a focused Bevy plugin.
  Parent plugins compose child plugins; unrelated systems are not registered from main.rs.
- **Event-driven communication:** communicate across domain boundaries through typed commands,
  messages, and events with clear ownership and lifecycle. Avoid hidden direct mutation.
- **Simulation authority:** only simulation systems apply validated changes to city state.
  Presentation and UI are consumers/producers of intent, not sources of truth.
- **Determinism:** use stable IDs, ordered collections, integer/fixed-point authoritative geometry,
  explicit command ordering, and validation before mutation.
- **Data-driven content:** tuneable content belongs in validated assets rather than hard-coded
  conditionals spread across systems.
- **Single Responsibility:** modules own one domain or one technical concern and expose narrow
  interfaces.

## Dependency rules

1. `main.rs` delegates process startup to the library API in `lib.rs` and returns Bevy's exit status.
2. `app.rs` installs engine defaults and top-level plugins.
3. Core may provide shared primitives and infrastructure; it must not depend on presentation and
   must not own road-domain coordinates or contracts.
4. `bekratos-sim` may use only the low-level Bevy dependencies `bevy_app`, `bevy_ecs`, and
   `bevy_time`, plus approved `serde` (derive) and `ron` 0.12 for validated data assets. It must
   never depend on the game crate, presentation, rendering, or UI. Road-domain types and commands
   are defined here.
   `RoadNetwork` keeps its fields private; any future serialization/deserialization in M6 must
   live inside `bekratos-sim` so it can access and validate the authoritative representation.
5. Presentation may read simulation state and Core primitives; it owns only visual output.
6. UI may read published state and submit typed commands; it must not write simulation state directly.
7. Data asset loading validates schemas and bounds before content enters simulation state.
8. Avoid cyclic module dependencies. If two domains need to communicate, define an owned contract
   in the narrowest shared layer.

## Fixed-tick schedule

The `bekratos-sim::SimulationPlugin` installs a `Time<Fixed>` resource and configures the
`FixedUpdate` schedule with three ordered sets: `ApplyCommands`, `Advance`, and `Publish`.
This makes the ordering contract effective even when a host application uses `SimulationPlugin`
without the game's `CorePlugin`. The set type is owned by `bekratos-sim` and re-exported through
`core::schedule` for application compatibility.

The fixed simulation tick rate is **10 Hz**, as explicitly selected by the repository owner for
M2. The game-time control boundary lives in `bekratos-sim`: `advance_simulation_clock` is ordered after
`ApplyCommands` and before `Advance`, and runs only when `SimulationRunning == true`. Systems in
`Advance` see the incremented tick for that fixed frame. The game crate may write the running
state but must not pause `Time<Virtual>`, because `FixedUpdate` follows virtual time. Keep
virtual time running so command processing and publication remain available during pause.

Speed changes continue to use `Time<Virtual>::set_relative_speed`; values such as 2.0 or 3.0
scale the virtual clock and therefore the frequency of fixed ticks without disabling
`ApplyCommands` or `Publish`.

The order of plugins in an `add_plugins((...))` tuple describes application composition and plugin
setup; it does **not** define the runtime execution order of the systems those plugins register.
Bevy systems are scheduled independently according to their schedules and explicit ordering
constraints. Use `SystemSet` and schedule configuration to define execution order.

## Determinism and scale

Authoritative tile coordinates, world positions, road control points, and road geometry must use
integer or fixed-point representations with explicit precision and bounds. Convert to `f32` only
when projecting the authoritative model into Bevy transforms, meshes, or other presentation data.
Do not use floating point values as the source of truth for topology, snapping, intersection identity,
or zoning.

Simulation systems run on explicit fixed ticks. Do not make gameplay outcomes depend on render FPS,
wall-clock timing, entity spawn order, or nondeterministic iteration. Large maps and populations
should be partitioned and processed with bounded work. Performance decisions should be measured
against representative workloads rather than guessed.

## Adding a new system

1. Identify the domain that owns the state and invariants.
2. Add the data model (components/resources) to `bekratos-sim`, not to rendering or UI.
3. Define commands for requested changes and events/messages for committed outcomes.
4. Implement validation and state transitions in simulation systems and assign them to the appropriate
   `SimulationSet`.
5. Add presentation as a read-only projection and UI as an intent adapter when needed.
6. Add tests for state transitions, invalid input, boundaries, ambiguity, and deterministic behavior.
7. Update this document and the milestone status when the architectural boundary changes.
