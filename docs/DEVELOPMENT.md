# Development Guide

## Toolchain

The repository pins Rust 1.100.1 in rust-toolchain.toml. The declared minimum supported Rust
version is 1.97.1, matching the Bevy 0.20.1 package requirement. The WebAssembly target is installed
with the toolchain file.

Install platform prerequisites before building Bevy:

- **Linux (Debian/Ubuntu):** build-essential, pkg-config, libudev-dev, libxkbcommon-dev, libwayland-dev, libx11-dev. On other Linux distributions, install the equivalent packages using that distribution's package manager.
- **Windows:** Visual Studio C++ Build Tools with the Desktop development with C++ workload.
- **macOS:** Xcode Command Line Tools.

## Common commands

~~~sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo check --locked --workspace --all-targets --all-features
cargo test --locked --workspace --all-targets --all-features
# Faster iterative development after the first compile (uses Bevy dynamic linking).
cargo dev
# Normal development run without dynamic linking.
cargo run -p bekratos-city
cargo build --locked -p bekratos-city --target wasm32-unknown-unknown --release
~~~

Linux packages above are installed by the shared Linux CI action. The WebAssembly command compiles
only a `.wasm` module; this repository does not yet have browser HTML, `wasm-bindgen`, or web packaging.

## Workspace and dependency boundaries

The root `bekratos-city` package is the game/application integration layer. The
`crates/bekratos-sim` package is the authoritative simulation library and is intentionally limited
to `bevy_app`, `bevy_ecs`, and `bevy_time`. Add domain data and systems to that
crate; do not add dependencies on the Bevy umbrella crate, rendering, assets, presentation, or UI.

The game crate re-exports the simulation crate as `bekratos_city::simulation` for application and
integration-test ergonomics. The simulation crate's `SimulationPlugin` owns and installs fixed-tick
phase ordering; `SimulationSet` is re-exported through `bekratos_city::core::schedule` for
application compatibility. `core/time.rs` owns M1 pause/speed controls (Space toggles pause; bracket keys select 1x–3x speed); this implementation is tracked in open PR #11 pending merge.

## Build profile trade-offs

Development builds use optimized project code and highly optimized dependencies to keep runtime
iteration representative. Debug information is limited to line tables for the game crate, while
dependency debug information is disabled to reduce linker memory use. Temporarily set
`[profile.dev].debug = true` when local-variable inspection is required.

The `cargo dev` alias runs the game with Bevy's `dynamic_linking` feature enabled for faster
incremental relinking. The feature is supplied on that command only and is not part of the normal
dependency feature set. Use ordinary `cargo run` or `cargo build --release` for non-dynamic
builds; do not distribute a dynamically linked development build.

The smaller explicit Bevy feature set also avoids optional functionality not currently used by the
game, including glTF scene loading, gamepad support, UI widgets, and system-information diagnostics.
Re-enable a feature only when the code actually needs it, and regenerate `Cargo.lock` through Cargo
rather than editing dependency entries by hand.

The first Bevy build still downloads and compiles the selected dependency graph; dynamic linking
improves subsequent iteration but does not make the initial compile free. Use incremental builds and
avoid unnecessary clean builds on constrained machines.

## Branch and pull request workflow

1. Create a focused branch from an up-to-date main.
2. Keep changes within one feature or maintenance concern.
3. Run formatting, Clippy, tests, and relevant platform builds locally.
4. Update architecture, milestone, and asset documentation when contracts change.
5. Open a pull request with scope, design decisions, tests, and known limitations.
6. Merge only after required CI checks pass and review feedback is resolved.

Use clear imperative commit messages, for example `feat(road): add deterministic segment validation`
or `chore(ci): pin toolchain and audit dependencies`. Do not force-push shared branches or rewrite
published history.

## Creating a plugin

Each plugin should own a narrow capability and be composed by its parent module. Keep registration
local to the owning module rather than adding feature systems directly in app.rs. Plugin registration
order is not a runtime system-ordering guarantee; use explicit schedules and `SystemSet` constraints.

~~~rust
use bevy_app::{App, Plugin};

pub(crate) struct ExampleDomainPlugin;

impl Plugin for ExampleDomainPlugin {
    fn build(&self, _app: &mut App) {
        // Register this domain's resources, messages, and systems here.
    }
}
~~~

The skeleton plugin is intentionally empty. When implementing it, register only systems and data
owned by that module. Keep initialization order explicit when one plugin requires another plugin's
resources or schedules.

## Fixed-tick scheduling and ambiguity checks

Simulation phases belong to the `FixedUpdate` schedule and are ordered with the public
`SimulationSet::{ApplyCommands, Advance, Publish}` contract. The current 10 Hz value is provisional
and must be confirmed before a milestone relies on it.

The `bekratos-sim` crate has a headless integration test that installs only `SimulationPlugin`,
sets `ScheduleBuildSettings::ambiguity_detection` to `LogLevel::Error`, and verifies that the
phases execute in order. This protects the schedule contract from accidentally depending on
`CorePlugin`. New systems should be assigned to the correct set and should not rely on plugin-add
order for execution order.

## Determinism

Authoritative tile coordinates, road control points, and geometry use integer or fixed-point source
data with explicit precision and bounds. `f32` is a derived representation for rendering only.
This keeps snapping, topology, and intersection decisions independent of floating-point rounding.

## Event-driven communication

- Use a **command** to request a state change; validate and apply it in the owning simulation domain.
- Publish an **event/message** after a state transition is committed so other systems can react.
- Keep one authoritative owner for each piece of mutable state.
- Do not let UI or presentation systems mutate domain state as a shortcut.
- Define payloads as typed data with clear lifetime, ordering, and failure semantics.
- Avoid hidden global callbacks and cross-domain direct writes.
- Use fixed-tick scheduling for simulation outcomes; render-frame schedules are for presentation.

## Coding standards

- Format with rustfmt and treat Clippy warnings as errors.
- Keep unsafe forbidden unless a separately reviewed decision establishes a concrete need.
- Prefer small domain modules, explicit types, bounded work, and deterministic transitions.
- Add tests alongside the owning domain for normal, boundary, and invalid cases.
- Do not add dependencies until an actual feature needs them; commit Cargo.lock because this is
  an application crate.
- Do not commit local environment files, generated build output, or profiling artifacts.
