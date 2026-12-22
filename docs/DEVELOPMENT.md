# Development Guide

## Toolchain

The repository pins Rust 1.100.1 in rust-toolchain.toml. The declared minimum supported Rust
version is 1.97.1, matching the Bevy 0.20.1 package requirement. The WebAssembly target is installed
with the toolchain file.

Install platform prerequisites before building Bevy:

- **Linux:** pkg-config, libudev-dev, libxkbcommon-dev, libwayland-dev, libx11-dev.
- **Windows:** Visual Studio C++ Build Tools with the Desktop development with C++ workload.
- **macOS:** Xcode Command Line Tools.

## Common commands

~~~sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo check --locked --workspace --all-targets --all-features
cargo test --locked --workspace --all-targets --all-features
cargo run -p bekratos-city
# Faster iterative builds after the first compile (uses Bevy dynamic linking).
cargo run -p bekratos-city --features bevy/dynamic_linking
cargo build --locked -p bekratos-city --target wasm32-unknown-unknown --release
~~~

Linux packages above are installed by the shared Linux CI action. The WebAssembly command compiles
only a `.wasm` module; this repository does not yet have browser HTML, `wasm-bindgen`, or web packaging.

## Build profile trade-offs

Development builds use optimized project code and highly optimized dependencies to keep runtime
iteration representative. Release builds use thin LTO and one codegen unit; this can improve final
code generation but makes clean release and WebAssembly builds take longer. For repeated local
iteration, `cargo run --features bevy/dynamic_linking` uses Bevy's dynamic linking feature without
declaring it as a project feature. Do not add that feature to the manifest's own `[features]` table.

The first Bevy build downloads and compiles a substantial dependency graph; use incremental builds
and avoid unnecessary clean builds on constrained machines.

## Branch and pull request workflow

1. Create a focused branch from an up-to-date main.
2. Keep changes within one feature or maintenance concern.
3. Run formatting, Clippy, tests, and relevant platform builds locally.
4. Update architecture, milestone, and asset documentation when contracts change.
5. Open a pull request with scope, design decisions, tests, and known limitations.
6. Merge only after required CI checks pass and review feedback is resolved.

Use clear imperative commit messages, for example feat(road): add deterministic segment validation
or chore(ci): pin toolchain and audit dependencies. Do not force-push shared branches or rewrite
published history.

## Creating a plugin

Each plugin should own a narrow capability and be composed by its parent module. Keep registration
local to the owning module rather than adding feature systems directly in app.rs. Plugin registration
order is not a runtime system-ordering guarantee; use explicit schedules and `SystemSet` constraints.

~~~rust
use bevy::prelude::{App, Plugin};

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
