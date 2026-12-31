//! Release-mode workload benchmark for M3 service allocation.
//! Run with: cargo run -p bekratos-sim --example services_bench --release

use std::time::Instant;

use bekratos_sim::{
    SimulationPlugin,
    building::{BuildingStage, parse_catalog},
    facility::{FacilityCatalog, FacilityCommand, FacilityCommandId, parse_facility_catalog},
    road::{RoadCommand, RoadCommandId, RoadNetwork, RoadTypeId, SegmentId, WorldPos},
    schedule::SimulationRunning,
    service::ServiceState,
    zoning::{CellId, ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity},
};
use bevy_app::{App, FixedUpdate};

const ROWS: [i64; 5] = [-700, -350, 0, 350, 700];
const SEGMENTS_PER_ROW: u64 = 1_000;
const HOUSES_PER_ROW: i64 = 1_000;
const FACILITIES_PER_ROW: u64 = 20;
const BUILDING_COUNT: usize = (SEGMENTS_PER_ROW * ROWS.len() as u64) as usize;
const ROAD_COUNT: usize = BUILDING_COUNT;
const FACILITY_COUNT: usize = (FACILITIES_PER_ROW * ROWS.len() as u64) as usize;

fn main() {
    let mut app = App::new();
    app.add_plugins(SimulationPlugin);
    let building_catalog = include_str!("../../../assets/buildings/catalog.ron").replace(
        "upgrade_after_ticks: Some(300)",
        "upgrade_after_ticks: None",
    );
    app.insert_resource(parse_catalog(&building_catalog).expect("building catalog must parse"));
    app.insert_resource(
        parse_facility_catalog(include_str!("../../../assets/services/facilities.ron"))
            .expect("facility catalog must parse"),
    );

    let mut command_id = 1_u64;
    for row in ROWS.iter().copied() {
        let z_mm = row * 8_000;
        for segment in 0..SEGMENTS_PER_ROW {
            let start_x = -4_000_000 + segment as i64 * 8_000;
            app.world_mut().write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(command_id),
                start: WorldPos::new(start_x, 0, z_mm),
                end: WorldPos::new(start_x + 8_000, 0, z_mm),
                road_type: RoadTypeId::new(1),
            });
            command_id += 1;
        }

        app.world_mut().run_schedule(FixedUpdate);
    }

    const FACILITY_DEFINITIONS: [&str; 20] = [
        "electricity_plant",
        "water_plant",
        "sewage_plant",
        "waste_depot",
        "electricity_plant",
        "water_plant",
        "sewage_plant",
        "waste_depot",
        "electricity_plant",
        "water_plant",
        "sewage_plant",
        "waste_depot",
        "police_station",
        "fire_station",
        "clinic",
        "school",
        "police_station",
        "fire_station",
        "clinic",
        "school",
    ];
    for (row_index, row) in ROWS.iter().copied().enumerate() {
        app.world_mut().write_message(ZoneCommand::SetZone {
            id: ZoneCommandId::new(10_000 + row_index as u64),
            from: CellId::new(-500, row + 2),
            to: CellId::new(HOUSES_PER_ROW - 501, row + 2),
            category: ZoneCategory::Residential,
            density: ZoneDensity::Low,
        });
        for (facility, definition_id) in FACILITY_DEFINITIONS.iter().enumerate() {
            app.world_mut().write_message(FacilityCommand::Place {
                id: FacilityCommandId::new(20_000 + command_id),
                cell: CellId::new(-500 + facility as i64 * 50, row + 1),
                definition_id: (*definition_id).to_owned(),
            });
            command_id += 1;
        }
    }
    app.world_mut().run_schedule(FixedUpdate);
    let setup_started = Instant::now();
    let mut ticks = 0_u32;
    while ticks < 2_000 {
        app.world_mut().run_schedule(FixedUpdate);
        ticks += 1;
        let buildings = app
            .world()
            .resource::<bekratos_sim::building::BuildingState>();
        if buildings.buildings().len() == BUILDING_COUNT
            && buildings.pending_events().is_empty()
            && buildings
                .buildings()
                .values()
                .all(|building| building.stage() == BuildingStage::Occupied)
        {
            break;
        }
    }
    let setup_elapsed = setup_started.elapsed();

    let building_state = app
        .world()
        .resource::<bekratos_sim::building::BuildingState>();
    let building_count = building_state.buildings().len();
    let occupied_count = building_state
        .buildings()
        .values()
        .filter(|building| building.stage() == BuildingStage::Occupied)
        .count();
    let pending_event_count = building_state.pending_events().len();
    if building_count != BUILDING_COUNT
        || occupied_count != BUILDING_COUNT
        || pending_event_count != 0
    {
        eprintln!(
            "benchmark setup incomplete: houses={building_count}/{BUILDING_COUNT}, occupied={occupied_count}/{BUILDING_COUNT}, pending_events={pending_event_count}"
        );
        std::process::exit(1);
    }

    // Consume the final occupancy CellChanged events before measuring an idle tick.
    app.world_mut().run_schedule(FixedUpdate);

    // Freeze lifecycle progression so the edit and idle measurements are not contaminated by
    // construction/upgrade events. ApplyCommands and service recomputation remain active.
    app.world_mut()
        .resource_mut::<SimulationRunning>()
        .set_running(false);
    app.world_mut().run_schedule(FixedUpdate);

    let roads = app.world().resource::<RoadNetwork>();
    let segment_to_remove: SegmentId = roads
        .segments()
        .nth(SEGMENTS_PER_ROW as usize * 2 + 500)
        .expect("benchmark road segment exists")
        .id();
    let before_segments = roads.segments().count();

    let edit_started = Instant::now();
    app.world_mut().write_message(RoadCommand::RemoveSegment {
        id: RoadCommandId::new(command_id + 1),
        segment_id: segment_to_remove,
    });
    app.world_mut().run_schedule(FixedUpdate);
    let edit_elapsed = edit_started.elapsed();

    // Consume any follow-up messages from the edit and warm the paused no-op path.
    app.world_mut().run_schedule(FixedUpdate);
    app.world_mut().run_schedule(FixedUpdate);
    let idle_started = Instant::now();
    app.world_mut().run_schedule(FixedUpdate);
    let idle_elapsed = idle_started.elapsed();

    let building_count = app
        .world()
        .resource::<bekratos_sim::building::BuildingState>()
        .buildings()
        .len();
    let facility_count = app
        .world()
        .resource::<bekratos_sim::facility::FacilityState>()
        .facilities()
        .len();
    let service_state = app.world().resource::<ServiceState>();
    let facility_catalog = app.world().resource::<FacilityCatalog>();

    println!("Bekratos City M3 services benchmark (release)");
    println!("roads_before_edit={before_segments} expected={ROAD_COUNT}");
    println!("houses={building_count} expected={BUILDING_COUNT}");
    println!("occupied_houses={occupied_count} expected={BUILDING_COUNT}");
    println!("pending_events={pending_event_count} expected=0");
    println!("facilities={facility_count} expected={FACILITY_COUNT}");
    println!(
        "building_ticks={ticks} setup_seconds={:.3}",
        setup_elapsed.as_secs_f64()
    );
    println!(
        "road_edit_ms={:.3} target_ms<10 result={}",
        edit_elapsed.as_secs_f64() * 1_000.0,
        if edit_elapsed.as_secs_f64() < 0.010 {
            "PASS"
        } else {
            "MISS"
        }
    );
    println!(
        "unchanged_tick_ms={:.3} target_ms<0.1 result={}",
        idle_elapsed.as_secs_f64() * 1_000.0,
        if idle_elapsed.as_secs_f64() < 0.000_1 {
            "PASS"
        } else {
            "MISS"
        }
    );
    println!(
        "recomputed_components={} services_enabled={} catalog_definitions={}",
        service_state.recomputed_components(),
        service_state.is_enabled(),
        facility_catalog.facilities().len()
    );

    if building_count != BUILDING_COUNT
        || occupied_count != BUILDING_COUNT
        || pending_event_count != 0
        || facility_count != FACILITY_COUNT
        || before_segments != ROAD_COUNT
    {
        eprintln!("benchmark setup did not reach its requested workload");
        std::process::exit(1);
    }
}
