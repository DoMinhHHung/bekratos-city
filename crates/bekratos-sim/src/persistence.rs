//! Versioned, transactional persistence for authoritative simulation source state.

use serde::{Deserialize, Serialize};

use crate::{
    building::{BuildingCatalog, BuildingState, PersistedBuilding},
    facility::{FacilityCatalog, FacilityState, PersistedFacility},
    road::{RoadNetwork, network::RoadSnapshot},
    schedule::{SimulationClock, SimulationRunning},
    zoning::{CellId, Zone, ZoningState},
};

const SAVE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistenceError {
    Encode(String),
    Decode(String),
    UnsupportedVersion(u32),
    InvalidState(String),
}

impl std::fmt::Display for PersistenceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Encode(message) => write!(formatter, "save serialization failed: {message}"),
            Self::Decode(message) => write!(formatter, "save parsing failed: {message}"),
            Self::UnsupportedVersion(version) => {
                write!(formatter, "unsupported save version {version}")
            }
            Self::InvalidState(message) => write!(formatter, "save validation failed: {message}"),
        }
    }
}

impl std::error::Error for PersistenceError {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveDocument {
    version: u32,
    road: RoadSnapshot,
    zones: Vec<(CellId, Zone)>,
    buildings: Vec<PersistedBuilding>,
    facilities: Vec<PersistedFacility>,
    clock: ClockSnapshot,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClockSnapshot {
    tick: u64,
    running: bool,
}

/// A completely validated candidate. It does not mutate the active Bevy world.
#[derive(Debug)]
pub struct LoadedSimulation {
    roads: RoadNetwork,
    zones: ZoningState,
    buildings: BuildingState,
    facilities: FacilityState,
    clock: SimulationClock,
    running: SimulationRunning,
}

impl LoadedSimulation {
    /// Consume the candidate into the authoritative resources for one exclusive world replace.
    pub fn into_resources(
        self,
    ) -> (
        RoadNetwork,
        ZoningState,
        BuildingState,
        FacilityState,
        SimulationClock,
        SimulationRunning,
    ) {
        (
            self.roads,
            self.zones,
            self.buildings,
            self.facilities,
            self.clock,
            self.running,
        )
    }
}

/// Serialize only authoritative source state; all indexes, caches and presentation are omitted.
pub fn encode(
    roads: &RoadNetwork,
    zones: &ZoningState,
    buildings: &BuildingState,
    facilities: &FacilityState,
    clock: &SimulationClock,
    running: &SimulationRunning,
) -> Result<String, PersistenceError> {
    let document = SaveDocument {
        version: SAVE_VERSION,
        road: roads.persistence_snapshot(),
        zones: zones.persistence_snapshot(),
        buildings: buildings.persistence_snapshot(),
        facilities: facilities.persistence_snapshot(),
        clock: ClockSnapshot {
            tick: clock.tick(),
            running: running.is_running(),
        },
    };
    ron::ser::to_string(&document).map_err(|error| PersistenceError::Encode(error.to_string()))
}

/// Parse and validate the entire candidate without changing any active resource or cache.
pub fn decode_candidate(
    source: &str,
    building_catalog: &BuildingCatalog,
    facility_catalog: &FacilityCatalog,
) -> Result<LoadedSimulation, PersistenceError> {
    let document: SaveDocument =
        ron::from_str(source).map_err(|error| PersistenceError::Decode(error.to_string()))?;
    if document.version != SAVE_VERSION {
        return Err(PersistenceError::UnsupportedVersion(document.version));
    }

    let roads = RoadNetwork::from_persistence_snapshot(document.road)
        .map_err(PersistenceError::InvalidState)?;
    let zones = ZoningState::from_persistence_snapshot(document.zones, &roads)
        .map_err(PersistenceError::InvalidState)?;
    let buildings = BuildingState::from_persistence_snapshot(
        document.buildings,
        &zones,
        building_catalog,
        document.clock.tick,
    )
    .map_err(PersistenceError::InvalidState)?;
    let facilities = FacilityState::from_persistence_snapshot(
        document.facilities,
        &roads,
        &zones,
        &buildings,
        facility_catalog,
    )
    .map_err(PersistenceError::InvalidState)?;

    Ok(LoadedSimulation {
        roads,
        zones,
        buildings,
        facilities,
        clock: SimulationClock::from_tick(document.clock.tick),
        running: SimulationRunning::from_running(document.clock.running),
    })
}

#[cfg(test)]
mod tests {
    use bevy_app::{App, FixedUpdate};

    use crate::{
        SimulationPlugin,
        building::{BuildingState, parse_catalog},
        facility::{FacilityState, parse_facility_catalog},
        road::{RoadCommand, RoadCommandId, RoadNetwork, RoadTypeId, WorldPos},
        schedule::{SimulationClock, SimulationRunning},
        zoning::{CellId, ZoneCategory, ZoneCommand, ZoneCommandId, ZoneDensity, ZoningState},
    };

    use super::{PersistenceError, decode_candidate, encode};

    fn catalogs() -> (
        crate::building::BuildingCatalog,
        crate::facility::FacilityCatalog,
    ) {
        (
            parse_catalog(include_str!("../../../assets/buildings/catalog.ron"))
                .expect("the shipped building catalog is valid"),
            parse_facility_catalog(include_str!("../../../assets/services/facilities.ron"))
                .expect("the shipped facility catalog is valid"),
        )
    }

    #[test]
    fn round_trip_preserves_source_roads_zones_buildings_and_clock() {
        let mut app = App::new();
        app.add_plugins(SimulationPlugin);
        let (building_catalog, facility_catalog) = catalogs();
        app.insert_resource(building_catalog.clone());
        app.insert_resource(facility_catalog.clone());

        app.world_mut()
            .write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(1),
                start: WorldPos::new(-40_000, 0, 0),
                end: WorldPos::new(40_000, 0, 0),
                road_type: RoadTypeId::new(1),
            })
            .expect("road command messages are initialized");
        app.world_mut().run_schedule(FixedUpdate);

        let cell = CellId::new(0, 2);
        app.world_mut()
            .write_message(ZoneCommand::SetZone {
                id: ZoneCommandId::new(2),
                from: cell,
                to: cell,
                category: ZoneCategory::Residential,
                density: ZoneDensity::Low,
            })
            .expect("zone command messages are initialized");
        app.world_mut().run_schedule(FixedUpdate);
        app.world_mut().run_schedule(FixedUpdate);
        app.world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(false);

        let roads = app.world().resource::<RoadNetwork>();
        let zones = app.world().resource::<ZoningState>();
        let buildings = app.world().resource::<BuildingState>();
        let facilities = app.world().resource::<FacilityState>();
        let clock = app.world().resource::<SimulationClock>();
        let running = app.world().resource::<SimulationRunning>();
        let encoded = encode(roads, zones, buildings, facilities, clock, running)
            .expect("source state serializes");

        let loaded = decode_candidate(&encoded, &building_catalog, &facility_catalog)
            .expect("saved candidate validates");
        let (
            loaded_roads,
            loaded_zones,
            loaded_buildings,
            loaded_facilities,
            loaded_clock,
            loaded_running,
        ) = loaded.into_resources();

        assert_eq!(&loaded_roads, roads);
        assert_eq!(loaded_zones.zones(), zones.zones());
        assert_eq!(&loaded_buildings, buildings);
        assert_eq!(&loaded_facilities, facilities);
        assert_eq!(loaded_clock.tick(), clock.tick());
        assert!(!loaded_running.is_running());
        assert_eq!(loaded_buildings.buildings().len(), 1);
        assert_eq!(loaded_buildings.pending_events().len(), 1);
    }

    #[test]
    fn malformed_unknown_fields_and_unsupported_versions_are_rejected() {
        let roads = RoadNetwork::default();
        let zones = ZoningState::default();
        let buildings = BuildingState::default();
        let facilities = FacilityState::default();
        let clock = SimulationClock::default();
        let running = SimulationRunning::default();
        let encoded = encode(&roads, &zones, &buildings, &facilities, &clock, &running)
            .expect("empty source state serializes");
        let (building_catalog, facility_catalog) = catalogs();

        let unknown = encoded.replacen("version:1", "version:1, unexpected:0", 1);
        assert!(matches!(
            decode_candidate(&unknown, &building_catalog, &facility_catalog),
            Err(PersistenceError::Decode(_))
        ));

        let unsupported = encoded.replacen("version:1", "version:2", 1);
        assert_eq!(
            decode_candidate(&unsupported, &building_catalog, &facility_catalog)
                .expect_err("unsupported version is rejected"),
            PersistenceError::UnsupportedVersion(2)
        );
    }

    #[test]
    fn rejected_candidate_does_not_mutate_source_resources() {
        let roads = RoadNetwork::default();
        let zones = ZoningState::default();
        let buildings = BuildingState::default();
        let facilities = FacilityState::default();
        let clock = SimulationClock::default();
        let running = SimulationRunning::default();
        let before = encode(&roads, &zones, &buildings, &facilities, &clock, &running)
            .expect("source snapshot serializes");
        let (building_catalog, facility_catalog) = catalogs();

        assert!(decode_candidate("not ron", &building_catalog, &facility_catalog).is_err());
        assert_eq!(
            encode(&roads, &zones, &buildings, &facilities, &clock, &running)
                .expect("source snapshot still serializes"),
            before
        );
    }
}
