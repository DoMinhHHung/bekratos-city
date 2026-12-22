# Bekratos City

**Bekratos City** is a simulation-first city builder combining ideas from the systemic depth and
creative freedom of *Cities: Skylines* and *Cities: Skylines II*. It is written in **Rust** with the
**Bevy** game engine.

The project is at its repository-foundation stage. This setup establishes the architecture and
tooling only; it does not yet implement roads, zoning, buildings, citizens, or other gameplay.

## Tech stack

- **Language:** Rust 2024 edition.
- **Game engine:** Bevy 0.20.1 with the `3d` and `ui` feature groups; Bevy default features are disabled.
- **Toolchain:** Rust 1.100.1; declared MSRV 1.97.1.
- **Desktop targets:** Windows, macOS, and Linux.
- **WebAssembly:** `wasm32-unknown-unknown` is compile-tested only; browser execution and packaging are not set up yet.
- **Quality and security:** rustfmt, Clippy, Cargo tests, cross-platform GitHub Actions, and
  cargo-audit.

## Architecture at a glance

The codebase is organized around four layers:

- **Core** — shared time, map primitives, persistence boundaries, and communication contracts.
- **Simulation** — authoritative city state and deterministic domain rules.
- **Presentation** — render entities, meshes, materials, animation, and visual effects derived
  from simulation state.
- **UI** — HUD, player tools, and information panels that submit intent and display outcomes.

**Simulation is the source of truth.** Presentation is a disposable visual projection, and UI
cannot directly mutate authoritative city state. Plugins compose each layer; domain communication
uses explicit commands and typed events/messages. Data-driven definitions are reserved under
assets/ and will be introduced with schema and validation rules in their owning milestones.

## Build and run

Install Rust using the pinned toolchain:

~~~sh
rustup toolchain install 1.100.1 --component rustfmt --component clippy --target wasm32-unknown-unknown
~~~

Install native prerequisites for your platform:

- **Linux:** sudo apt-get install pkg-config libudev-dev libxkbcommon-dev libwayland-dev libx11-dev
- **Windows:** Visual Studio C++ Build Tools with Desktop development with C++.
- **macOS:** xcode-select --install

Then run the desktop Bevy application (window title: **Bekratos City**):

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

The WebAssembly command only compiles a `.wasm` module. The repository does not yet include an `index.html`, a `wasm-bindgen` step, or browser packaging/serving support; it is not a runnable browser release yet.

The first Bevy build compiles a large engine dependency graph. Release and WebAssembly builds also use thin LTO, which can increase build time. See [Development Guide](docs/DEVELOPMENT.md) for profile trade-offs and faster iterative development.

## Repository layout

~~~text
src/
├── lib.rs         # Shared public plugin/application API
├── main.rs        # Desktop executable entry point
├── app.rs         # Bevy application composition
├── core/          # Shared time, map, save, and event foundations
├── simulation/    # Road, zoning, building, citizen, traffic, utility, service, economy, transport
├── presentation/  # Meshes, citizen visuals, and effects
└── ui/            # HUD, tools, and panels
assets/
├── buildings/
├── roads/
├── services/
└── utilities/
docs/
├── ARCHITECTURE.md
├── DEVELOPMENT.md
├── MILESTONES.md
└── ROADMAP.md
.github/workflows/ci.yml
~~~

## Development workflow

Work on focused feature branches and open pull requests against main. Run rustfmt, Clippy,
tests, and relevant platform checks before requesting review. CI validates Linux, Windows, macOS,
the MSRV, WebAssembly, and the committed dependency lockfile. Keep simulation rules in simulation,
visual projection in presentation, and player interaction in UI.

## Documentation

- [Architecture](docs/ARCHITECTURE.md)
- [Milestones and status](docs/MILESTONES.md)
- [Development guide](docs/DEVELOPMENT.md)
- [Long-term roadmap](docs/ROADMAP.md)
- [Data asset conventions](assets/README.md)

## Milestone status

The authoritative milestone states, scope, and acceptance criteria live in [Milestones](docs/MILESTONES.md). A milestone is marked Done only after its criteria are met and CI passes on the merged revision.

## License

Licensed under the MIT License (LICENSE).
