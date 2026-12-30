//! Reproducible headless zoning/building workload measurements.
//!
//! Run with: cargo run --locked -p bekratos-sim --example zoning_bench --release

use std::hint::black_box;
use std::time::{Duration, Instant};

use bekratos_sim::building::{BuildingCatalog, BuildingState, parse_catalog};
use bekratos_sim::road::{RoadCommand, RoadCommandId, RoadNetwork, RoadTypeId, WorldPos};
use bekratos_sim::schedule::SimulationClock;
use bekratos_sim::zoning::{
    CellId, ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity, ZoningState,
};
use bevy_app::{App, FixedUpdate};
use bevy_ecs::prelude::World;

const ROAD_COUNT: usize = 5_000;
const ZONED_CELL_COUNT: usize = 10_000;

fn send_road(world: &mut World, id: u64, start: WorldPos, end: WorldPos) {
    world
        .write_message(RoadCommand::BuildStraight {
            id: RoadCommandId::new(id),
            start,
            end,
            road_type: RoadTypeId::new(1),
        })
        .expect("road command messages are initialized");
}

fn send_zone(
    world: &mut World,
    id: u64,
    from: CellId,
    to: CellId,
    category: ZoneCategory,
    density: ZoneDensity,
) {
    world
        .write_message(ZoneCommand::SetZone {
            id: ZoneCommandId::new(id),
            from,
            to,
            category,
            density,
        })
        .expect("zone command messages are initialized");
}

fn run_tick(app: &mut App) {
    app.world_mut().run_schedule(FixedUpdate);
}

fn measure_road_edit(app: &mut App, id: u64, start: WorldPos, end: WorldPos) -> Duration {
    let before = app.world().resource::<RoadNetwork>().segments().count();
    send_road(app.world_mut(), id, start, end);
    let started = Instant::now();
    run_tick(app);
    let elapsed = started.elapsed();
    let after = app.world().resource::<RoadNetwork>().segments().count();
    assert_eq!(after, before + 1, "benchmark road edit must be accepted");
    elapsed
}

fn build_road_network(app: &mut App) {
    let mut next_id = 1_u64;
    send_road(
        app.world_mut(),
        next_id,
        WorldPos::new(-16_000_000, 0, 0),
        WorldPos::new(16_000_000, 0, 0),
    );
    next_id += 1;

    let mut added = 1_usize;
    'rows: for row in 0..100_i64 {
        let z = -15_000_000 + row * 300_000;
        if z.abs() < 100_000 {
            continue;
        }
        for column in 0..100_i64 {
            if added == ROAD_COUNT {
                break 'rows;
            }
            let x = -15_000_000 + column * 300_000;
            send_road(
                app.world_mut(),
                next_id,
                WorldPos::new(x, 0, z),
                WorldPos::new(x + 8_000, 0, z),
            );
            next_id += 1;
            added += 1;
        }
    }
    assert_eq!(added, ROAD_COUNT);

    run_tick(app);
    let actual = app.world().resource::<RoadNetwork>().segments().count();
    assert_eq!(actual, ROAD_COUNT, "all benchmark roads must be accepted");
}

fn create_ten_thousand_zones(app: &mut App) {
    let rows = [-3_i64, -2, 1, 2];
    let mut command_id = 100_000_u64;
    for z in rows {
        let mut x = -1_250_i64;
        while x <= 1_249 {
            let end_x = (x + 1_023).min(1_249);
            send_zone(
                app.world_mut(),
                command_id,
                CellId::new(x, z),
                CellId::new(end_x, z),
                ZoneCategory::Residential,
                ZoneDensity::Low,
            );
            command_id += 1;
            x = end_x + 1;
        }
    }
    run_tick(app);
    let actual = app.world().resource::<ZoningState>().zone_count();
    assert_eq!(
        actual, ZONED_CELL_COUNT,
        "expected 10,000 eligible zoned cells"
    );
}

fn main() {
    let mut app = App::new();
    app.add_plugins(bekratos_sim::SimulationPlugin);

    let setup_started = Instant::now();
    build_road_network(&mut app);
    app.insert_resource(
        parse_catalog(include_str!("../../../assets/buildings/catalog.ron"))
            .expect("shipped building catalog must parse"),
    );
    create_ten_thousand_zones(&mut app);
    let setup_elapsed = setup_started.elapsed();

    // Clear and re-zone a 32x32 rectangle so the timed SetZone command changes real cells.
    app.world_mut().remove_resource::<BuildingCatalog>();
    app.world_mut()
        .write_message(ZoneCommand::ClearZone {
            id: ZoneCommandId::new(200_000),
            from: CellId::new(0, 1),
            to: CellId::new(31, 32),
        })
        .expect("zone command messages are initialized");
    run_tick(&mut app);

    send_zone(
        app.world_mut(),
        200_001,
        CellId::new(0, 1),
        CellId::new(31, 32),
        ZoneCategory::Industrial,
        ZoneDensity::High,
    );
    let set_zone_started = Instant::now();
    run_tick(&mut app);
    let set_zone_elapsed = set_zone_started.elapsed();
    app.insert_resource(
        parse_catalog(include_str!("../../../assets/buildings/catalog.ron"))
            .expect("shipped building catalog must parse"),
    );

    let short_road_elapsed = measure_road_edit(
        &mut app,
        300_001,
        WorldPos::new(0, 0, 16_000),
        WorldPos::new(8_000, 0, 16_000),
    );
    let two_km_road_elapsed = measure_road_edit(
        &mut app,
        300_002,
        WorldPos::new(-1_000_000, 0, -16_000),
        WorldPos::new(1_000_000, 0, -16_000),
    );

    while app.world().resource::<SimulationClock>().tick() < 51 {
        run_tick(&mut app);
    }
    let tick_started = Instant::now();
    run_tick(&mut app);
    let tick_elapsed = tick_started.elapsed();

    let road_count = app.world().resource::<RoadNetwork>().segments().count();
    let zone_count = app.world().resource::<ZoningState>().zone_count();
    let building_count = app.world().resource::<BuildingState>().buildings().len();
    let pending_count = app
        .world()
        .resource::<BuildingState>()
        .pending_events()
        .len();
    let rustc = std::process::Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .unwrap_or_else(|| "rustc version unavailable".to_owned());

    println!("Bekratos City zoning/building benchmark (release)");
    println!(
        "OS/arch: {}/{}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!("Toolchain: {rustc}");
    println!("Setup: {setup_elapsed:?}");
    println!("Road segments: {road_count}");
    println!("Zoned cells after road edits: {zone_count}");
    println!("SetZone 1,024-cell rectangle / 5,000 road segments: {set_zone_elapsed:?}");
    println!("Short road edit + reconciliation: {short_road_elapsed:?}");
    println!("2 km road edit + reconciliation: {two_km_road_elapsed:?}");
    println!(
        "One due-event simulation tick: {tick_elapsed:?} (buildings={building_count}, pending_events={pending_count})"
    );
    println!(
        "SetZone target (<5 ms): {}",
        if set_zone_elapsed < Duration::from_millis(5) {
            "met"
        } else {
            "not met"
        }
    );
    black_box((road_count, zone_count, building_count, pending_count));
}
