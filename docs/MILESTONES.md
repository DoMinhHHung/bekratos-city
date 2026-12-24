# Milestones

Milestone status is one of:

- **Preparing:** scoped and designed; implementation has not started.
- **In Progress:** actively being implemented or reviewed.
- **Done:** acceptance criteria are met and required CI checks pass on the merged revision.
- **Blocked:** progress is stopped by an unresolved dependency or decision, which must be recorded.

## Milestone 0 — Foundation

**Status: Done**

Establish the reproducible repository, toolchain, CI pipeline, and architectural boundaries for the game.

Completed:
- Rust workspace structure with the game/application crate and the independent `crates/bekratos-sim` simulation crate.
- Binary/library entry points and the top-level application composition.
- Core, Simulation, Presentation, and UI plugin skeletons, composed by the application without moving domain ownership into the game crate.
- The simulation-owned fixed-tick schedule and a headless SimulationPlugin integration smoke test.
- Pinned Rust 1.100.1 toolchain, declared Rust 1.97.1 MSRV, committed lockfile, formatting/Clippy components, and the `wasm32-unknown-unknown` target.
- Cross-platform CI foundations for Linux, Windows, and macOS, including locked workspace checks/tests, formatting, Clippy, WebAssembly compilation, and dependency auditing.
- Foundational architecture, development, and milestone documentation.

Acceptance evidence:
- Required CI for the current `main` revision completes successfully.
- Formatting, Clippy with warnings denied, locked workspace checks, and workspace tests are part of the CI contract.
- The pinned toolchain and WebAssembly target are reproducible from the committed toolchain configuration.
- The simulation plugin can be started and tested headlessly without the game window or rendering stack.
- No gameplay or road simulation feature is included in M0.

## Milestone 1 — Road System

**Status: In Progress**

Milestone 1 is split into two strictly ordered delivery stages. **M1a must be implemented, tested, and accepted in full before M1b work starts.** M1b is blocked until M1a is Done.

### M1a — Road Simulation (Headless)

**Status: In Progress**

Implement the authoritative, deterministic road network and its editing commands entirely in `bekratos-sim`. This stage has no rendering, camera, mouse tool, or window dependency.

Scope:
- Build and remove straight road segments deterministically.
- Snap candidate endpoints to existing road nodes, split segments, and create shared nodes at crossings.
- Use an explicit Plan → Apply flow. Planning and validation are read-only; a rejected command must not mutate any part of `RoadNetwork`.
- Process road commands while the game is paused, without advancing simulation time.
- Keep topology and geometry in integer millimetre coordinates, with bounded intersection/split work.
- Cover the complete behavior with headless unit and integration tests.

Acceptance criteria:
- A three-arm junction produces exactly **4 nodes and 3 segments**.
- A four-way crossing produces exactly **5 nodes and 4 segments**.
- Applying the same ordered command sequence to equivalent initial networks produces identical nodes, segments, IDs, and outcomes.
- A rejected command leaves `RoadNetwork` unchanged, including topology, IDs/allocators, and revision.
- A valid road command can be applied while the simulation is paused; the simulation clock does not advance.
- Removing a segment removes any endpoint node that becomes isolated, while nodes still used by other segments remain.
- Tests run headlessly and do not require Bevy rendering, windowing, or presentation plugins.

The canonical design and implementation contract is [Road System — M1a](design/road-system-m1a.md).

### M1b — Road Presentation + Tool

**Status: Blocked — depends on M1a acceptance**

This stage may start only after M1a is Done and its acceptance criteria have passed.

Scope:
- Player camera controls.
- A temporary ground/terrain surface for visual orientation.
- Simple road meshes generated as a read-only projection of simulation state.
- A Road Tool that translates mouse input to `WorldPos` and then submits a `RoadCommand` to the simulation.

Constraints:
- The tool must not directly mutate `RoadNetwork`.
- Presentation reads simulation state and committed outcomes; it does not own road topology.
- No M1b feature may be used as a substitute for missing M1a headless behavior.

Acceptance criteria:
- Camera input works without changing simulation state.
- The temporary ground is presentation-only.
- Road meshes can be rebuilt from authoritative road state.
- The Road Tool performs only input-to-command translation and displays committed outcomes.
- Invalid tool requests leave simulation state unchanged through the M1a Plan → Apply contract.

## Milestone 2 — Zoning and Buildings

**Status: Preparing**

Connect zoning decisions to parcel/frontage rules and the building lifecycle.

Scope:
- Zone categories and density/land-use policies.
- Building definitions loaded from versioned data assets.
- Placement, construction, occupancy, upgrade, and removal lifecycle.
- Explicit interactions with roads and land ownership/frontage.

Acceptance criteria:
- Asset validation rejects malformed or incompatible definitions.
- Building transitions are deterministic and tested.
- Zoning and building state remain independent from mesh/entity lifetime.

## Milestone 3 — Utilities and Public Services

**Status: Preparing**

Model city infrastructure networks and service coverage.

Scope:
- Electricity, water, sewage, waste, and capacity/coverage calculations.
- Police, fire, health, education, and emergency service systems.
- Service and utility definitions in data assets.
- Bounded network updates and clear service outcome events.

Acceptance criteria:
- Coverage and capacity rules have deterministic tests.
- Network changes invalidate only affected areas.
- Service state is queryable without reading presentation entities.

## Milestone 4 — Citizens, Traffic, and Transport

**Status: Preparing**

Introduce population simulation and movement at city scale.

Scope:
- Households, citizen lifecycle, needs, and activity demand.
- Traffic demand, routing, congestion, and network capacity.
- Public transport lines, schedules, stops, and passenger movement.
- Simulation workload budgets and scalable spatial indexing.

Acceptance criteria:
- Citizen and traffic outcomes are independent of render FPS.
- Routing and movement have bounded work and regression tests.
- Visual representations can be recreated from authoritative state.

## Milestone 5 — Economy and City Management

**Status: Preparing**

Add the feedback loops that make city planning meaningful.

Scope:
- Taxes, income, operating costs, budgets, and debt policy.
- Land/building value, demand, and city-level indicators.
- Player policies and their impact on services, utilities, and population.
- Explicit economy events and explainable financial reports.

Acceptance criteria:
- Financial ledgers reconcile through deterministic tests.
- Every balance change has an identifiable simulation cause.
- Economy rules are data-driven where tuning is expected.

## Milestone 6 — Persistence, Content, and Release Readiness

**Status: Preparing**

Make cities portable and prepare distribution across supported platforms.

Scope:
- Versioned save/load format and migration strategy.
- Content validation, asset compatibility, and mod/content boundaries.
- Performance budgets, profiling, accessibility, and usability.
- Desktop packaging and WebAssembly delivery workflow.

Acceptance criteria:
- Save files round-trip and migrate from supported versions.
- Corrupt or incompatible saves fail safely without partial world mutation.
- Platform builds and release artifacts are reproducible.
