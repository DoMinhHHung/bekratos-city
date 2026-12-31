# Bekratos City

**Bekratos City** is a simulation-first city builder combining ideas from the systemic depth and
creative freedom of *Cities: Skylines* and *Cities: Skylines II*. It is written in **Rust** with the
**Bevy** game engine.

Milestones, current status, and acceptance criteria are maintained in
[MILESTONES.md](docs/MILESTONES.md).

## Tech stack

- **Language:** Rust 2024 edition.
- **Game engine:** Bevy 0.20.1 with `3d` and `ui` features.
- **Simulation library:** `bekratos-sim`, using Bevy's `bevy_app`, `bevy_ecs`, and `bevy_time` crates only.
- **Toolchain:** Rust 1.100.1; declared MSRV 1.97.1.
- **Targets:** Windows, macOS, Linux, and WebAssembly compile target (`wasm32-unknown-unknown`).
- **Quality and security:** rustfmt, Clippy, Cargo tests, cross-platform GitHub Actions, and `cargo-audit`.

## Architecture at a glance

The codebase is organized around four layers:

- **Core** — application game-time controls (pause/speed), persistence boundaries, and communication
  contracts. World tiles and chunks will be owned by `bekratos-sim` when introduced in M2.
- **Simulation** — authoritative city state, deterministic domain rules, and fixed-tick scheduling in the independent `bekratos-sim` crate.
- **Presentation** — render entities, meshes, materials, animation, and visual effects derived from simulation state.
- **UI** — HUD, player tools, and information panels that submit intent and display outcomes.

**Simulation is the source of truth.** The simulation crate cannot depend on the Bevy umbrella crate, rendering, presentation, or UI. Presentation is a disposable visual projection, and UI cannot directly mutate authoritative city state. Data-driven definitions are reserved under `assets/` and will be introduced with schema and validation rules in their owning milestones.

The `bekratos-sim` `SimulationPlugin` installs the fixed-tick schedule and orders `ApplyCommands`, `Advance`, and `Publish`. Its 10 Hz rate is provisional and must be confirmed before M1 depends on it. Pause/speed controls remain an M1 responsibility of `core/time.rs`.

## Build and run

Install `rustup` first from [https://rustup.rs](https://rustup.rs), then install the pinned toolchain:

~~~sh
rustup toolchain install 1.100.1 --component rustfmt --component clippy --target wasm32-unknown-unknown
~~~

Install native prerequisites for your platform:

- **Linux (Debian/Ubuntu):** `sudo apt-get install build-essential pkg-config libudev-dev libxkbcommon-dev libwayland-dev libx11-dev`. On other Linux distributions, install the equivalent packages using that distribution's package manager.
- **Windows:** Visual Studio C++ Build Tools with Desktop development with C++.
- **macOS:** `xcode-select --install`

Run the desktop application:

~~~sh
cargo run -p bekratos-city
~~~

Useful validation commands:

~~~sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo check --locked --workspace --all-targets --all-features
cargo test --locked --workspace --all-targets --all-features
cargo build --locked -p bekratos-city --target wasm32-unknown-unknown --release
~~~

WebAssembly is compile-tested only; browser execution and packaging are not set up.

## Repository layout

~~~text
crates/
└── bekratos-sim/
    ├── Cargo.toml
    └── src/
        ├── lib.rs
        ├── schedule.rs
        └── road/, zoning/, building/, citizen/, traffic/, utility/, service/, economy/, transport/
src/
├── lib.rs
├── main.rs
├── app.rs
├── core/          # Shared foundations and game-time pause/speed controls
├── presentation/  # Meshes, camera, citizen visuals, and effects
└── ui/            # HUD, tools, and panels
assets/
docs/
.github/workflows/ci.yml
~~~

## Development workflow

Work on focused feature branches and open pull requests against main. Run rustfmt, Clippy,
tests, and relevant platform checks before requesting review. Keep authoritative simulation rules in
`bekratos-sim`, visual projection in presentation, and player interaction in UI. Use explicit
`SimulationSet` ordering rather than plugin-add order.

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Milestones and status](docs/MILESTONES.md)
- [Development guide](docs/DEVELOPMENT.md)
- [Long-term roadmap](docs/ROADMAP.md)
- [Data asset conventions](assets/README.md)

## Milestone status

- **M0 — Foundation:** Done.
- **M1a — Road Simulation (Headless):** Done.
- **M1b — Road Presentation + Tool:** Done.
- **M1 — Road System:** In Progress; pause/speed controls are implemented in open PR #11 and await merge plus required CI.

The authoritative milestone scope and acceptance criteria live in [Milestones](docs/MILESTONES.md).

## License

Licensed under the [MIT License](LICENSE).
