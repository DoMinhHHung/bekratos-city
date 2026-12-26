//! Release-mode microbenchmark for deterministic straight-road construction.
//!
//! Run with:
//! `cargo run --release -p bekratos-sim --example road_bench`

use std::time::Instant;

use bekratos_sim::{
    SimulationPlugin,
    road::{RoadCommand, RoadCommandId, RoadNetwork, RoadTypeId, WorldPos},
};
use bevy_app::{App, FixedUpdate};

fn benchmark_build(count: usize) {
    let mut app = App::new();
    app.add_plugins(SimulationPlugin);

    let started = Instant::now();
    for index in 0..count {
        let column = i64::try_from(index % 100).expect("column fits in i64");
        let row = i64::try_from(index / 100).expect("row fits in i64");
        let x = (column - 50) * 100_000;
        let z = (row - 50) * 100_000;

        app.world_mut()
            .write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(u64::try_from(index + 1).expect("command ID fits in u64")),
                start: WorldPos::new(x, 0, z),
                end: WorldPos::new(x + 8_000, 0, z),
                road_type: RoadTypeId::new(1),
            })
            .expect("road command buffer is initialized");
        app.world_mut().run_schedule(FixedUpdate);
    }
    let elapsed = started.elapsed();

    let network = app.world().resource::<RoadNetwork>();
    assert_eq!(
        network.segments().count(),
        count,
        "every benchmark command must create exactly one road"
    );

    println!("{count:>5} roads: {:.3} s", elapsed.as_secs_f64());
}

fn main() {
    for count in [1_000, 5_000, 10_000] {
        benchmark_build(count);
    }
}
