//! Release benchmark for the M4a employment and traffic calculation.
//!
//! Run with:
//! cargo run --release -p bekratos-sim --bin traffic_bench
//!
//! Setup time is reported separately from the measured traffic calculation.

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use bekratos_sim::{
    SimulationPlugin,
    building::{BuildingStage, BuildingState, parse_catalog},
    facility::parse_facility_catalog,
    road::{RoadCommand, RoadCommandId, RoadNetwork, RoadTypeId, WorldPos},
    traffic::TrafficState,
    zoning::{CellId, ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity, ZoningState},
};
use bevy_app::{App, FixedUpdate};

const ROAD_SEGMENTS: usize = 5_000;
const RESIDENTIAL_HOMES: usize = 5_000;
const HOME_WORKERS: u64 = 20;
const JOB_CAPACITY: u64 = 40;
const ROW_COUNT: usize = 77;
const FULL_ROW_SEGMENTS: usize = 64;
const LAST_ROW_SEGMENTS: usize = 60;
const ROW_SPACING_MM: i64 = 48_000;
const TILE_SIZE_MM: i64 = 8_000;
const EXTRA_HOMES: usize = RESIDENTIAL_HOMES - 4_462;

const BENCHMARK_BUILDINGS: &str = r#"
(
    version: 1,
    buildings: [
        (id: "commercial_high_1", category: commercial, density: high, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 40),
        (id: "commercial_low_1", category: commercial, density: low, level: 1, construction_ticks: 1, upgrade_after_ticks: Some(1), capacity: 40),
        (id: "commercial_low_2", category: commercial, density: low, level: 2, construction_ticks: 1, upgrade_after_ticks: None, capacity: 40),
        (id: "industrial_high_1", category: industrial, density: high, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 40),
        (id: "industrial_low_1", category: industrial, density: low, level: 1, construction_ticks: 1, upgrade_after_ticks: Some(1), capacity: 40),
        (id: "industrial_low_2", category: industrial, density: low, level: 2, construction_ticks: 1, upgrade_after_ticks: None, capacity: 40),
        (id: "residential_high_1", category: residential, density: high, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 20),
        (id: "residential_low_1", category: residential, density: low, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 20),
    ],
)
"#;

#[derive(Debug, Clone, Copy)]
enum JobLayout {
    NearbySurplus,
    OneEndSurplus,
    DistributedShortage,
}

impl JobLayout {
    const ALL: [Self; 3] = [
        Self::NearbySurplus,
        Self::OneEndSurplus,
        Self::DistributedShortage,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::NearbySurplus => "surplus-nearby",
            Self::OneEndSurplus => "surplus-one-end",
            Self::DistributedShortage => "distributed-shortage",
        }
    }

    const fn job_count(self) -> usize {
        match self {
            Self::DistributedShortage => 250,
            Self::NearbySurplus | Self::OneEndSurplus => 3_000,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct RoadEdge {
    row: usize,
    column: usize,
}

fn main() -> Result<(), String> {
    let repetitions = std::env::args()
        .nth(1)
        .map(|value| {
            value
                .parse::<usize>()
                .map_err(|error| format!("invalid repetition count '{value}': {error}"))
        })
        .transpose()?
        .unwrap_or(5);
    if repetitions == 0 {
        return Err("benchmark repetitions must be greater than zero".to_owned());
    }

    for layout in JobLayout::ALL {
        for repetition in 1..=repetitions {
            let setup_started = Instant::now();
            let mut app = prepare_scenario(layout)?;
            let setup_elapsed = setup_started.elapsed();
            validate_scenario(&app, layout)?;

            println!(
                "scenario={} repetition={repetition}/{repetitions} setup_ms={:.3} roads={} homes={} jobs={}",
                layout.label(),
                setup_elapsed.as_secs_f64() * 1_000.0,
                ROAD_SEGMENTS,
                RESIDENTIAL_HOMES,
                layout.job_count()
            );

            measure_traffic(&mut app, layout, repetition)?;
        }
    }
    Ok(())
}

fn prepare_scenario(layout: JobLayout) -> Result<App, String> {
    let building_catalog = parse_catalog(BENCHMARK_BUILDINGS).map_err(|error| error.to_string())?;
    let facility_catalog =
        parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
            .map_err(|error| error.to_string())?;
    facility_catalog
        .validate_for_buildings(&building_catalog)
        .map_err(|error| error.to_string())?;

    let mut app = App::new();
    app.add_plugins(SimulationPlugin);
    app.insert_resource(building_catalog);
    app.insert_resource(facility_catalog);

    let road_edges = queue_linear_road_chain(&mut app)?;
    if road_edges.len() != ROAD_SEGMENTS {
        return Err(format!(
            "benchmark fixture created {} road commands instead of {ROAD_SEGMENTS}",
            road_edges.len()
        ));
    }
    app.world_mut().run_schedule(FixedUpdate);

    let roads = app.world().resource::<RoadNetwork>();
    let actual_roads = roads.segments().count();
    if actual_roads != ROAD_SEGMENTS {
        return Err(format!(
            "road fixture produced {actual_roads} segments instead of {ROAD_SEGMENTS}"
        ));
    }

    let (homes, job_candidates) = frontage_cells(&road_edges);
    if homes.len() != 4_462 || job_candidates.len() <= EXTRA_HOMES {
        return Err(format!(
            "invalid frontage fixture: {} primary homes and {} job cells",
            homes.len(),
            job_candidates.len()
        ));
    }

    let extra_homes = &job_candidates[..EXTRA_HOMES];
    let mut all_homes = homes;
    all_homes.extend_from_slice(extra_homes);
    if all_homes.len() != RESIDENTIAL_HOMES
        || all_homes.iter().copied().collect::<BTreeSet<_>>().len() != RESIDENTIAL_HOMES
    {
        return Err("residential fixture does not contain 5,000 unique cells".to_owned());
    }

    let available_jobs = &job_candidates[EXTRA_HOMES..];
    let jobs = select_jobs(layout, available_jobs);
    if jobs.len() != layout.job_count()
        || jobs.iter().copied().collect::<BTreeSet<_>>().len() != layout.job_count()
    {
        return Err("job fixture has the wrong number of unique cells".to_owned());
    }

    let mut command_id = 1_u64;
    for cell in all_homes {
        app.world_mut()
            .write_message(ZoneCommand::SetZone {
                id: ZoneCommandId::new(command_id),
                from: cell,
                to: cell,
                category: ZoneCategory::Residential,
                density: ZoneDensity::Low,
            })
            .ok_or_else(|| {
                "could not queue residential zone: message buffer unavailable".to_owned()
            })?;
        command_id = command_id.saturating_add(1);
    }
    for (index, cell) in jobs.into_iter().enumerate() {
        let category = if index % 2 == 0 {
            ZoneCategory::Commercial
        } else {
            ZoneCategory::Industrial
        };
        app.world_mut()
            .write_message(ZoneCommand::SetZone {
                id: ZoneCommandId::new(command_id),
                from: cell,
                to: cell,
                category,
                density: ZoneDensity::Low,
            })
            .ok_or_else(|| "could not queue job zone: message buffer unavailable".to_owned())?;
        command_id = command_id.saturating_add(1);
    }
    app.world_mut().run_schedule(FixedUpdate);

    let expected_jobs = layout.job_count();
    let mut ready = false;
    for _ in 0..4_000 {
        app.world_mut().run_schedule(FixedUpdate);
        if scenario_buildings_ready(app.world().resource::<BuildingState>(), expected_jobs) {
            ready = true;
            break;
        }
    }
    if !ready {
        let state = app.world().resource::<BuildingState>();
        return Err(format!(
            "building fixture did not converge: {} buildings, {} empty zoned cells",
            state.buildings().len(),
            state.empty_zoned_cells().len()
        ));
    }

    Ok(app)
}

fn queue_linear_road_chain(app: &mut App) -> Result<Vec<RoadEdge>, String> {
    let mut edges = Vec::with_capacity(ROAD_SEGMENTS);
    let mut command_id = 1_u64;

    for row in 0..ROW_COUNT {
        let row_segments = if row + 1 == ROW_COUNT {
            LAST_ROW_SEGMENTS
        } else {
            FULL_ROW_SEGMENTS
        };
        let mut x = if row % 2 == 0 {
            0
        } else {
            FULL_ROW_SEGMENTS as i64 * TILE_SIZE_MM
        };
        let z = row as i64 * ROW_SPACING_MM;

        for _ in 0..row_segments {
            let next_x = if row % 2 == 0 {
                x + TILE_SIZE_MM
            } else {
                x - TILE_SIZE_MM
            };
            let column = (x.min(next_x) / TILE_SIZE_MM) as usize;
            app.world_mut()
                .write_message(RoadCommand::BuildStraight {
                    id: RoadCommandId::new(command_id),
                    start: WorldPos::new(x, 0, z),
                    end: WorldPos::new(next_x, 0, z),
                    road_type: RoadTypeId::new(1),
                })
                .ok_or_else(|| {
                    "could not queue road command: message buffer unavailable".to_owned()
                })?;
            edges.push(RoadEdge { row, column });
            command_id = command_id.saturating_add(1);
            x = next_x;
        }

        if row + 1 < ROW_COUNT {
            let next_z = z + ROW_SPACING_MM;
            app.world_mut()
                .write_message(RoadCommand::BuildStraight {
                    id: RoadCommandId::new(command_id),
                    start: WorldPos::new(x, 0, z),
                    end: WorldPos::new(x, 0, next_z),
                    road_type: RoadTypeId::new(1),
                })
                .ok_or_else(|| {
                    "could not queue connector road: message buffer unavailable".to_owned()
                })?;
            edges.push(RoadEdge {
                row,
                column: (x / TILE_SIZE_MM) as usize,
            });
            command_id = command_id.saturating_add(1);
        }
    }

    if command_id != ROAD_SEGMENTS as u64 + 1 {
        return Err(format!(
            "road command allocator ended at {command_id}, expected {}",
            ROAD_SEGMENTS + 1
        ));
    }
    Ok(edges)
}

fn frontage_cells(edges: &[RoadEdge]) -> (Vec<CellId>, Vec<CellId>) {
    let mut home_cells = Vec::with_capacity(4_462);
    let mut job_cells = Vec::with_capacity(4_385);

    for edge in edges {
        let row_segments = if edge.row + 1 == ROW_COUNT {
            LAST_ROW_SEGMENTS
        } else {
            FULL_ROW_SEGMENTS
        };

        if edge.column >= 3 && edge.column <= row_segments - 4 {
            home_cells.push(CellId::new(edge.column as i64, (edge.row * 6 + 2) as i64));
        }
        if edge.column >= 3 && edge.column <= row_segments - 5 {
            job_cells.push(CellId::new(
                (edge.column + 1) as i64,
                (edge.row * 6) as i64 - 2,
            ));
        }
    }
    (home_cells, job_cells)
}

fn select_jobs(layout: JobLayout, available: &[CellId]) -> Vec<CellId> {
    let count = layout.job_count();
    match layout {
        JobLayout::OneEndSurplus => available.iter().copied().take(count).collect(),
        JobLayout::NearbySurplus | JobLayout::DistributedShortage => (0..count)
            .map(|index| available[index * available.len() / count])
            .collect(),
    }
}

fn scenario_buildings_ready(state: &BuildingState, expected_jobs: usize) -> bool {
    let mut homes = 0_usize;
    let mut jobs = 0_usize;
    for building in state.buildings().values() {
        if building.stage() != BuildingStage::Occupied {
            return false;
        }
        match building.definition().category {
            ZoneCategory::Residential => {
                if building.level() != 1 || building.capacity() != HOME_WORKERS {
                    return false;
                }
                homes += 1;
            }
            ZoneCategory::Commercial | ZoneCategory::Industrial => {
                if building.level() != 2 || building.capacity() != JOB_CAPACITY {
                    return false;
                }
                jobs += 1;
            }
        }
    }
    homes == RESIDENTIAL_HOMES && jobs == expected_jobs
}

fn validate_scenario(app: &App, layout: JobLayout) -> Result<(), String> {
    let roads = app.world().resource::<RoadNetwork>();
    if roads.segments().count() != ROAD_SEGMENTS {
        return Err("road count changed after scenario setup".to_owned());
    }

    let buildings = app.world().resource::<BuildingState>();
    let zones = app.world().resource::<ZoningState>();
    let mut homes = 0_usize;
    let mut jobs = 0_usize;
    let mut home_capacity = 0_u64;
    let mut job_capacity = 0_u64;
    let mut accessible_buildings = 0_usize;

    for (cell, building) in buildings.buildings() {
        if building.stage() != BuildingStage::Occupied {
            return Err("benchmark includes a non-occupied building".to_owned());
        }
        if zones.zone(*cell).is_some() {
            accessible_buildings += 1;
        }
        match building.definition().category {
            ZoneCategory::Residential => {
                homes += 1;
                home_capacity = home_capacity.saturating_add(building.capacity());
            }
            ZoneCategory::Commercial | ZoneCategory::Industrial => {
                jobs += 1;
                job_capacity = job_capacity.saturating_add(building.capacity());
            }
        }
    }

    if homes != RESIDENTIAL_HOMES || home_capacity != 100_000 {
        return Err(format!(
            "residential preflight mismatch: {homes} homes and {home_capacity} workers"
        ));
    }
    if jobs != layout.job_count() || job_capacity != layout.job_count() as u64 * JOB_CAPACITY {
        return Err(format!(
            "job preflight mismatch: {jobs} jobs and {job_capacity} job capacity"
        ));
    }
    if accessible_buildings != homes + jobs || zones.zones().len() != homes + jobs {
        return Err(format!(
            "only {accessible_buildings} of {} occupied buildings have road access",
            homes + jobs
        ));
    }

    Ok(())
}

fn measure_traffic(app: &mut App, layout: JobLayout, repetition: usize) -> Result<(), String> {
    let expected_workers = (RESIDENTIAL_HOMES as u64) * HOME_WORKERS;
    let job_capacity = (layout.job_count() as u64) * JOB_CAPACITY;
    let expected_employed = expected_workers.min(job_capacity);

    app.world_mut().insert_resource(TrafficState::default());
    let calculation_started = Instant::now();
    let mut longest_tick = Duration::ZERO;
    let mut ticks = 0_u64;

    loop {
        let tick_started = Instant::now();
        app.world_mut().run_schedule(FixedUpdate);
        longest_tick = longest_tick.max(tick_started.elapsed());
        ticks = ticks.saturating_add(1);

        let traffic = app.world().resource::<TrafficState>();
        if traffic.pending_components() == 0 {
            break;
        }
        if ticks > 50_000 {
            return Err(format!(
                "{} calculation exceeded 50,000 fixed ticks",
                layout.label()
            ));
        }
    }

    let total_elapsed = calculation_started.elapsed();
    let totals = app.world().resource::<TrafficState>().totals();
    if totals.workers != expected_workers {
        return Err(format!(
            "{} published {} workers, expected {expected_workers}; some homes may be inaccessible",
            layout.label(),
            totals.workers
        ));
    }
    if totals.employed != expected_employed
        || totals.unemployed != expected_workers - expected_employed
    {
        return Err(format!(
            "{} assignment mismatch: employed {}, unemployed {}, expected {} / {}",
            layout.label(),
            totals.employed,
            totals.unemployed,
            expected_employed,
            expected_workers - expected_employed
        ));
    }

    println!(
        "scenario={} repetition={} roads={} homes={} workers={} job_capacity={} employed={} unemployed={} ticks={} longest_tick_ms={:.3} full_calculation_ms={:.3} tick_under_10ms={}",
        layout.label(),
        repetition,
        ROAD_SEGMENTS,
        RESIDENTIAL_HOMES,
        totals.workers,
        job_capacity,
        totals.employed,
        totals.unemployed,
        ticks,
        longest_tick.as_secs_f64() * 1_000.0,
        total_elapsed.as_secs_f64() * 1_000.0,
        longest_tick < Duration::from_millis(10)
    );
    Ok(())
}
