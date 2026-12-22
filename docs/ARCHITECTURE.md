# Architecture

## Goals

Bekratos City uses a data-oriented, plugin-based Bevy architecture. The design keeps authoritative
city simulation separate from the systems that draw the world or present player controls. This
initial structure is intentionally a skeleton: it establishes ownership boundaries without
introducing game rules prematurely.

## Layer model

### Core

The src/core directory contains shared runtime foundations: game time, map primitives, save/load
boundaries, and cross-system communication contracts. Core provides common infrastructure; it
should not become a dumping ground for domain rules.

### Simulation

The src/simulation directory is the authoritative model of the city. It owns domain data,
validation, deterministic state transitions, and the consequences of player or AI commands.
Domain modules include roads, zoning, buildings, citizens, traffic, utilities, public services,
economy, and transport.

Simulation may use Bevy's application and ECS infrastructure, but it must not import rendering,
windowing, visual-effect, or UI APIs. It must not depend on presentation or ui.

### Presentation

The src/presentation directory reads simulation state and builds render-facing entities, meshes,
materials, animations, and transient effects. Presentation is a projection of authoritative data.
A visual entity may be rebuilt or discarded without changing the simulated city.

### UI

The src/ui directory owns HUD elements, editing tools, and information panels. UI translates player
input into explicit intents or commands and displays state/events. It must not directly mutate
authoritative simulation data.

### Data assets

The assets directory holds versioned, data-driven definitions for buildings, roads, services,
utilities, and future content. The schema, loader, validation policy, and migration rules must be
agreed by the owning milestone before production data is added.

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
- **Data-driven content:** tuneable content belongs in validated assets rather than hard-coded
  conditionals spread across systems.
- **Single Responsibility:** modules own one domain or one technical concern and expose narrow
  interfaces.

## Dependency rules

1. `main.rs` delegates process startup to the library API in `lib.rs` and returns Bevy's exit status.
2. `app.rs` installs engine defaults and top-level plugins.
3. core may provide shared primitives and infrastructure; it must not depend on presentation.
4. simulation may depend on core and other simulation contracts, but never on presentation or UI.
5. presentation may read simulation state and core primitives; it owns only visual output.
6. ui may read published state and submit commands; it must not write simulation state directly.
7. Data asset loading validates schemas and bounds before content enters simulation state.
8. Avoid cyclic module dependencies. If two domains need to communicate, define an owned contract
   in the narrowest shared layer.

## Plugin composition and system ordering

The order of plugins in an `add_plugins((...))` tuple describes application composition and plugin setup; it does **not** define the runtime execution order of the systems those plugins register. Bevy systems are scheduled independently according to their schedules and explicit ordering constraints.

When one system phase must run before another, define named `SystemSet`s and configure the required order with `.chain()`, `.before()`, or `.after()` on the relevant schedule. For simulation, use the fixed-tick schedule and explicit sets for command application, state advancement, and outcome publication. Do not rely on the order of `add_plugins` calls as a system-ordering contract.

## Adding a new system

1. Identify the domain that owns the state and invariants.
2. Add the data model (components/resources) to that domain, not to rendering or UI.
3. Define commands for requested changes and events/messages for committed outcomes.
4. Implement validation and state transitions in simulation systems with explicit scheduling.
5. Add presentation as a read-only projection and UI as an intent adapter when needed.
6. Add tests for state transitions, invalid input, boundaries, and deterministic behavior.
7. Update this document and the milestone status when the architectural boundary changes.

## Determinism and scale

Simulation systems should use explicit fixed-tick scheduling once the time milestone defines the
tick policy. Do not make gameplay outcomes depend on render frame rate, wall-clock timing, entity
spawn order, or nondeterministic iteration. Large maps and populations should be partitioned and
processed with bounded work. Performance decisions should be measured against representative
workloads rather than guessed.
