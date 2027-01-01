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

Milestone 1 is delivered in two ordered stages. M1a and M1b are complete and accepted. The milestone also includes game-time pause/speed controls. Their implementation is in open PR #11; M1 therefore remains In Progress until that PR is merged and the required checks pass on the merged revision.

### M1a — Road Simulation (Headless)

**Status: Done**

Implement the authoritative, deterministic road network and its editing commands entirely in
`bekratos-sim`. This stage has no rendering, camera, mouse tool, or window dependency.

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

Completion evidence:
- The repository owner accepted M1a and merged [PR #7](https://github.com/DoMinhHHung/bekratos-city/pull/7).
- The merge commit on `main` is `fb0fd4c531fec9ef77662e0bf572e54ea1031965`.
- GitHub Actions [run #88](https://github.com/DoMinhHHung/bekratos-city/actions/runs/52240070687) on that exact commit completed **7/7 jobs successfully**: Format and Clippy, Workspace tests, WebAssembly build, Windows check, macOS check, MSRV check (1.97.1), and Dependency security audit. macOS is confirmed passing on the merged revision.

The canonical design and implementation contract is [Road System — M1a](design/road-system-m1a.md).

### M1b — Road Presentation + Tool

**Status: Done**

Project the accepted M1a road state into simple render meshes and provide a basic player camera and
road editing tool. M1b is a game-crate Presentation/UI feature; it does not change
`bekratos-sim` APIs or behavior.

Scope:
- An RTS-style camera rig with keyboard panning, yaw rotation, and mouse-wheel zoom.
- A flat, presentation-only 4 km × 4 km ground surface centered at the world origin.
- Simple road-segment and road-node meshes projected from the current read-only `RoadNetwork`.
- A Road Tool for two-click straight-road construction and click-to-remove interaction.
- A small HUD with tool mode, cursor coordinates, and command-correlated results.

Constraints:
- UI and Presentation may read `RoadNetwork`; neither may obtain `ResMut<RoadNetwork>`.
- UI submits `RoadCommand` messages only. The simulation remains the only owner of topology mutation.
- Meshes and visual entities must be reconstructible from the current network state; do not rely only on `RoadOutcome`.
- Use the simulation's existing Plan → Apply and command-result contracts. Do not add a simulation API for presentation convenience.
- Roads remain straight and planar. No curves, elevation, terrain simulation, zoning, buildings, traffic, or persistence work is included.

Acceptance criteria:
- Camera controls use real elapsed time and do not mutate `RoadNetwork` or `SimulationClock`.
- Ground, road meshes, and node visuals are presentation-only.
- Road entities reconcile by stable `SegmentId`/`NodeId` identity after build, split, remove, and rejected commands.
- A clean visual projection rebuilt from state produces the same segment and node entity sets.
- The Road Tool converts a valid downward ray to the (y=0) plane in integer millimetres; invalid rays or unfocused/out-of-window input never submit commands.
- Preview validation uses read-only `RoadNetwork::plan`, is recalculated when the cursor's millimetre coordinate or network revision changes, or when an action starts/cancels and invalidates the cached start-point-dependent preview; it does not display inferred snap output.
- One completed user action emits one command and its HUD feedback is correlated by `RoadCommandId`.

The M1b implementation contract is [Road Presentation + Tool — M1b](design/road-presentation-m1b.md).

Completion evidence:
- The repository owner accepted M1b and merged [PR #8](https://github.com/DoMinhHHung/bekratos-city/pull/8).
- The merge commit on `main` is `ccbb0ddc5d82ab6d169ac72877013b3119ca2119` (PR head before merge: `0b417bb`).
- GitHub Actions [run #109](https://github.com/DoMinhHHung/bekratos-city/actions/runs/52725286218) on that exact commit completed **7/7 jobs successfully**, including macOS: Format and Clippy, Workspace tests, WebAssembly build, Windows check, macOS check, MSRV check (1.97.1), and Dependency security audit.

## Milestone 2 — Zoning and Buildings

**Status: In Progress**

Connect zoning decisions to parcel/frontage rules and the building lifecycle.

Scope:
- Zone categories and density/land-use policies.
- Building definitions loaded from versioned data assets.
- Placement, construction, occupancy, upgrade, and removal lifecycle.
- Explicit interactions with roads and frontage. Land ownership is explicitly deferred to M5.

Acceptance criteria:
- Asset validation rejects malformed or incompatible definitions.
- Building transitions are deterministic and tested.
- Zoning and building state remain independent from mesh/entity lifetime.

## Milestone 3 — Utilities and Public Services

**Status: In Progress**

M3 is split into headless simulation and game presentation. Simulation and the 5,000-road / 5,000-building / 100-facility benchmark are under review in PR #12; facility placement tools, startup catalog loading, and service overlays are under review in stacked PR #13. M3 remains In Progress until both changes are accepted, merged, and their required CI passes on the merged revision.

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
