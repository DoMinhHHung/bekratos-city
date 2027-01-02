//! Save/load boundaries and serialization orchestration.
//! This layer owns filesystem operations, not simulation domain rules.

use std::collections::BTreeSet;

use bevy::ecs::message::Messages;
use bevy::prelude::{App, ButtonInput, KeyCode, Plugin, Resource, Update, World};

use crate::{
    simulation::{
        building::{BuildingCatalog, BuildingState},
        facility::{FacilityCatalog, FacilityCommand, FacilityCommandResult, FacilityState},
        persistence,
        road::{RoadCommand, RoadCommandResult, RoadNetwork},
        schedule::{SimulationClock, SimulationRunning},
        service::ServiceState,
        zoning::{CellChanged, CellId, ZoneCommand, ZoneCommandResult, ZoningState},
    },
};

#[derive(Resource, Debug, Default)]
pub(crate) struct SaveStatus {
    message: String,
}

impl SaveStatus {
    pub(crate) fn message(&self) -> &str {
        &self.message
    }

    fn set(&mut self, message: impl Into<String>) {
        self.message = message.into();
    }
}

const SAVE_PATH: &str = "saves/quicksave.ron";

pub(super) struct SavePlugin;

impl Plugin for SavePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SaveStatus>()
            .add_systems(Update, process_save_hotkeys);
    }
}

/// One exclusive system keeps candidate validation and the resource replacement indivisible.
fn process_save_hotkeys(world: &mut World) {
    let (save_pressed, load_pressed) = world
        .get_resource::<ButtonInput<KeyCode>>()
        .map(|keys| {
            (
                keys.just_pressed(KeyCode::F5),
                keys.just_pressed(KeyCode::F9),
            )
        })
        .unwrap_or((false, false));

    if !save_pressed && !load_pressed {
        return;
    }

    #[cfg(target_arch = "wasm32")]
    {
        let _ = (save_pressed, load_pressed);
        world
            .resource_mut::<SaveStatus>()
            .set("Save/load unavailable in WASM");
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        if save_pressed {
            save_active_world(world);
        } else if load_pressed {
            load_saved_world(world);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn save_active_world(world: &mut World) {
    let encoded = {
        let roads = world.resource::<RoadNetwork>();
        let zones = world.resource::<ZoningState>();
        let buildings = world.resource::<BuildingState>();
        let facilities = world.resource::<FacilityState>();
        let clock = world.resource::<SimulationClock>();
        let running = world.resource::<SimulationRunning>();
        persistence::encode(roads, zones, buildings, facilities, clock, running)
    };

    let result = encoded
        .map_err(|error| error.to_string())
        .and_then(|contents| {
            write_save_atomic(SAVE_PATH, contents.as_bytes()).map_err(|error| error.to_string())
        });

    let message = match result {
        Ok(()) => format!("Saved: {SAVE_PATH}"),
        Err(error) => format!("Save failed: {error}"),
    };
    world.resource_mut::<SaveStatus>().set(message);
}

#[cfg(not(target_arch = "wasm32"))]
fn load_saved_world(world: &mut World) {
    let result = std::fs::read_to_string(SAVE_PATH)
        .map_err(|error| format!("cannot read {SAVE_PATH}: {error}"))
        .and_then(|contents| {
            let (building_catalog, facility_catalog) = (
                world.resource::<BuildingCatalog>(),
                world.resource::<FacilityCatalog>(),
            );
            persistence::decode_candidate(&contents, building_catalog, facility_catalog)
                .map_err(|error| error.to_string())
        });

    match result {
        Ok(candidate) => {
            apply_candidate(world, candidate);
            world
                .resource_mut::<SaveStatus>()
                .set(format!("Loaded: {SAVE_PATH}"));
        }
        Err(error) => {
            world
                .resource_mut::<SaveStatus>()
                .set(format!("Load failed: {error}"));
        }
    }
}

fn apply_candidate(world: &mut World, candidate: persistence::LoadedSimulation) {
    let mut changed_cells = BTreeSet::<CellId>::new();
    {
        let zones = world.resource::<ZoningState>();
        changed_cells.extend(zones.zones().keys().copied());
        let buildings = world.resource::<BuildingState>();
        changed_cells.extend(buildings.buildings().keys().copied());
        let facilities = world.resource::<FacilityState>();
        changed_cells.extend(facilities.facilities().keys().copied());
    }

    let (roads, zones, buildings, facilities, clock, running) = candidate.into_resources();
    changed_cells.extend(zones.zones().keys().copied());
    changed_cells.extend(buildings.buildings().keys().copied());
    changed_cells.extend(facilities.facilities().keys().copied());

    world.insert_resource(roads);
    world.insert_resource(zones);
    world.insert_resource(buildings);
    world.insert_resource(facilities);
    world.insert_resource(clock);
    world.insert_resource(running);
    world.insert_resource(ServiceState::default());

    // Discard queued commands and stale command results from the pre-load world.
    world.resource_mut::<Messages<RoadCommand>>().clear();
    world.resource_mut::<Messages<RoadCommandResult>>().clear();
    world.resource_mut::<Messages<ZoneCommand>>().clear();
    world.resource_mut::<Messages<ZoneCommandResult>>().clear();
    world.resource_mut::<Messages<FacilityCommand>>().clear();
    world.resource_mut::<Messages<FacilityCommandResult>>().clear();
    world.resource_mut::<Messages<CellChanged>>().clear();

    crate::ui::cancel_tool_interaction_after_load(world);
    crate::presentation::invalidate_projection_caches_after_load(world);

    // Cell projection and M3 overlay readers rebuild only the affected cell set.
    for cell in changed_cells {
        world
            .write_message(CellChanged(cell))
            .expect("simulation plugin registers CellChanged messages");
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn write_save_atomic(path: &str, contents: &[u8]) -> std::io::Result<()> {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::Path;

    let destination = Path::new(path);
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)?;
    }
    let temporary = destination.with_extension("ron.tmp");
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&temporary)?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);

    if let Err(error) = fs::rename(&temporary, destination) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::{fs, path::PathBuf};

    use super::write_save_atomic;

    #[test]
    fn atomic_save_replaces_the_destination_only_after_a_complete_temp_write() {
        let directory =
            std::env::temp_dir().join(format!("bekratos-save-{}", std::process::id()));
        fs::create_dir_all(&directory).expect("test directory is created");
        let path: PathBuf = directory.join("quicksave.ron");
        fs::write(&path, "previous").expect("previous save is written");

        write_save_atomic(path.to_str().unwrap(), b"complete")
            .expect("atomic save replaces the destination");

        assert_eq!(
            fs::read_to_string(&path).expect("saved file can be read"),
            "complete"
        );
        let temporary = path.with_extension("ron.tmp");
        assert!(!temporary.exists());
        fs::remove_dir_all(directory).expect("test directory is removed");
    }
}
