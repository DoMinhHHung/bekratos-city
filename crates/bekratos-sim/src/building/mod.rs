//! Data-driven building catalog and deterministic construction lifecycle.

use std::collections::{BTreeMap, BTreeSet};

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::message::MessageWriter;
use bevy_ecs::prelude::{Res, ResMut, Resource};
use bevy_ecs::schedule::IntoScheduleConfigs;
use serde::{Deserialize, Serialize};

use crate::{
    schedule::{SimulationClock, SimulationSet},
    service::ServiceState,
    zoning::{CellChanged, CellId, Zone, ZoneCategory, ZoneDensity, ZoningState},
};

const CATALOG_VERSION: u32 = 1;
const MAX_BUILDINGS_STARTED_PER_TICK: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildingDefinition {
    pub id: String,
    pub category: ZoneCategory,
    pub density: ZoneDensity,
    pub level: u32,
    pub construction_ticks: u64,
    pub upgrade_after_ticks: Option<u64>,
    pub capacity: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogDocument {
    version: u32,
    buildings: Vec<BuildingDefinition>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    Parse(String),
    UnsupportedVersion(u32),
    Empty,
    DuplicateId(String),
    ZeroConstructionTicks(String),
    ZeroCapacity(String),
    MissingLevelOne {
        category: ZoneCategory,
        density: ZoneDensity,
    },
    NonContiguousLevels {
        category: ZoneCategory,
        density: ZoneDensity,
    },
    UpgradeScheduleMismatch(String),
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(message) => write!(formatter, "RON parse error: {message}"),
            Self::UnsupportedVersion(version) => {
                write!(formatter, "unsupported building catalog version {version}")
            }
            Self::Empty => formatter.write_str("building catalog contains no entries"),
            Self::DuplicateId(id) => write!(formatter, "duplicate building id '{id}'"),
            Self::ZeroConstructionTicks(id) => {
                write!(formatter, "building '{id}' has zero construction_ticks")
            }
            Self::ZeroCapacity(id) => write!(formatter, "building '{id}' has zero capacity"),
            Self::MissingLevelOne { category, density } => write!(
                formatter,
                "catalog has no level 1 entry for {category:?}/{density:?}"
            ),
            Self::NonContiguousLevels { category, density } => write!(
                formatter,
                "catalog levels are not contiguous from 1 for {category:?}/{density:?}"
            ),
            Self::UpgradeScheduleMismatch(id) => {
                write!(
                    formatter,
                    "building '{id}' has an inconsistent upgrade_after_ticks"
                )
            }
        }
    }
}

impl std::error::Error for CatalogError {}

#[derive(Resource, Debug, Clone)]
pub struct BuildingCatalog {
    entries: Vec<BuildingDefinition>,
    by_level: BTreeMap<(ZoneCategory, ZoneDensity, u32), Vec<usize>>,
}

impl BuildingCatalog {
    pub fn entries(&self) -> &[BuildingDefinition] {
        &self.entries
    }

    pub fn select(
        &self,
        category: ZoneCategory,
        density: ZoneDensity,
        level: u32,
        cell: CellId,
    ) -> Option<&BuildingDefinition> {
        let indices = self.by_level.get(&(category, density, level))?;
        if indices.is_empty() {
            return None;
        }
        let hash = cell.x.wrapping_mul(73_856_093) ^ cell.z.wrapping_mul(19_349_663);
        let index = hash.rem_euclid(indices.len() as i64) as usize;
        self.entries.get(indices[index])
    }
}

pub fn parse_catalog(source: &str) -> Result<BuildingCatalog, CatalogError> {
    let document: CatalogDocument =
        ron::from_str(source).map_err(|error| CatalogError::Parse(error.to_string()))?;
    if document.version != CATALOG_VERSION {
        return Err(CatalogError::UnsupportedVersion(document.version));
    }
    if document.buildings.is_empty() {
        return Err(CatalogError::Empty);
    }

    let mut entries = document.buildings;
    let mut ids = BTreeSet::new();
    let mut levels = BTreeMap::<(ZoneCategory, ZoneDensity), BTreeSet<u32>>::new();

    for entry in &entries {
        if !ids.insert(entry.id.clone()) {
            return Err(CatalogError::DuplicateId(entry.id.clone()));
        }
        if entry.construction_ticks == 0 {
            return Err(CatalogError::ZeroConstructionTicks(entry.id.clone()));
        }
        if entry.capacity == 0 {
            return Err(CatalogError::ZeroCapacity(entry.id.clone()));
        }
        levels
            .entry((entry.category, entry.density))
            .or_default()
            .insert(entry.level);
    }

    for category in [
        ZoneCategory::Residential,
        ZoneCategory::Commercial,
        ZoneCategory::Industrial,
    ] {
        for density in [ZoneDensity::Low, ZoneDensity::High] {
            let Some(pair_levels) = levels.get(&(category, density)) else {
                return Err(CatalogError::MissingLevelOne { category, density });
            };
            if !pair_levels.contains(&1) {
                return Err(CatalogError::MissingLevelOne { category, density });
            }
            for (index, level) in pair_levels.iter().copied().enumerate() {
                if level != index as u32 + 1 {
                    return Err(CatalogError::NonContiguousLevels { category, density });
                }
            }
        }
    }

    for entry in &entries {
        let has_next_level = entry.level.checked_add(1).is_some_and(|next_level| {
            levels
                .get(&(entry.category, entry.density))
                .is_some_and(|pair_levels| pair_levels.contains(&next_level))
        });
        if entry.upgrade_after_ticks.is_some() != has_next_level {
            return Err(CatalogError::UpgradeScheduleMismatch(entry.id.clone()));
        }
    }

    entries.sort_by(|left, right| left.id.cmp(&right.id));
    let mut by_level = BTreeMap::<(ZoneCategory, ZoneDensity, u32), Vec<usize>>::new();
    for (index, entry) in entries.iter().enumerate() {
        by_level
            .entry((entry.category, entry.density, entry.level))
            .or_default()
            .push(index);
    }

    Ok(BuildingCatalog { entries, by_level })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildingStage {
    Constructing { completes_at: u64 },
    Occupied,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Building {
    definition: BuildingDefinition,
    stage: BuildingStage,
}

impl Building {
    pub fn definition(&self) -> &BuildingDefinition {
        &self.definition
    }

    pub const fn stage(&self) -> BuildingStage {
        self.stage
    }

    pub const fn level(&self) -> u32 {
        self.definition.level
    }

    pub const fn capacity(&self) -> u64 {
        self.definition.capacity
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum PersistedBuildingStage {
    Constructing { completes_at: u64 },
    Occupied,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PersistedBuilding {
    cell: CellId,
    definition_id: String,
    level: u32,
    stage: PersistedBuildingStage,
    pending_event_tick: Option<u64>,
}

#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct BuildingState {
    buildings: BTreeMap<CellId, Building>,
    empty_zoned_cells: BTreeSet<CellId>,
    pending_events: BTreeSet<(u64, CellId)>,
    pending_by_cell: BTreeMap<CellId, u64>,
}

impl BuildingState {
    pub(crate) fn persistence_snapshot(&self) -> Vec<PersistedBuilding> {
        self.buildings
            .iter()
            .map(|(cell, building)| PersistedBuilding {
                cell: *cell,
                definition_id: building.definition.id.clone(),
                level: building.definition.level,
                stage: match building.stage {
                    BuildingStage::Constructing { completes_at } => {
                        PersistedBuildingStage::Constructing { completes_at }
                    }
                    BuildingStage::Occupied => PersistedBuildingStage::Occupied,
                },
                pending_event_tick: self.pending_by_cell.get(cell).copied(),
            })
            .collect()
    }

    pub(crate) fn from_persistence_snapshot(
        records: Vec<PersistedBuilding>,
        zones: &ZoningState,
        catalog: &BuildingCatalog,
        current_tick: u64,
    ) -> Result<Self, String> {
        let mut state = Self::default();
        for record in records {
            if !record.cell.is_within_world_bounds() {
                return Err(format!(
                    "building cell ({}, {}) is outside world bounds",
                    record.cell.x, record.cell.z
                ));
            }
            let zone = zones.zone(record.cell).ok_or_else(|| {
                format!(
                    "building at ({}, {}) has no matching zone",
                    record.cell.x, record.cell.z
                )
            })?;
            let definition = catalog
                .entries()
                .iter()
                .find(|definition| definition.id == record.definition_id)
                .cloned()
                .ok_or_else(|| format!("unknown building definition '{}'", record.definition_id))?;
            if definition.level != record.level
                || definition.category != zone.category
                || definition.density != zone.density
            {
                return Err(format!(
                    "building '{}' does not match its saved level and zone",
                    record.definition_id
                ));
            }

            let stage = match record.stage {
                PersistedBuildingStage::Constructing { completes_at } => {
                    if record.pending_event_tick != Some(completes_at)
                        || completes_at <= current_tick
                    {
                        return Err(format!(
                            "constructing building '{}' has an invalid completion event",
                            record.definition_id
                        ));
                    }
                    BuildingStage::Constructing { completes_at }
                }
                PersistedBuildingStage::Occupied => {
                    match (definition.upgrade_after_ticks, record.pending_event_tick) {
                        (Some(_), Some(event_tick)) if event_tick > current_tick => {}
                        (None, None) => {}
                        _ => {
                            return Err(format!(
                                "occupied building '{}' has an invalid upgrade event",
                                record.definition_id
                            ));
                        }
                    }
                    BuildingStage::Occupied
                }
            };

            let cell = record.cell;
            if state
                .buildings
                .insert(cell, Building { definition, stage })
                .is_some()
            {
                return Err(format!("duplicate building cell ({}, {})", cell.x, cell.z));
            }
            if let Some(event_tick) = record.pending_event_tick
                && (!state.pending_events.insert((event_tick, cell))
                    || state.pending_by_cell.insert(cell, event_tick).is_some())
            {
                return Err("building pending events contain duplicates".to_owned());
            }
        }

        state.empty_zoned_cells = zones
            .zones()
            .keys()
            .filter(|cell| !state.buildings.contains_key(cell))
            .copied()
            .collect();
        Ok(state)
    }

    pub fn buildings(&self) -> &BTreeMap<CellId, Building> {
        &self.buildings
    }

    pub fn building(&self, cell: CellId) -> Option<&Building> {
        self.buildings.get(&cell)
    }

    pub fn empty_zoned_cells(&self) -> &BTreeSet<CellId> {
        &self.empty_zoned_cells
    }

    pub fn pending_events(&self) -> &BTreeSet<(u64, CellId)> {
        &self.pending_events
    }

    pub(crate) fn on_zone_changed(&mut self, cell: CellId, remains_zoned: bool) -> bool {
        let had_building = self.buildings.remove(&cell).is_some();
        let had_pending = self.pending_by_cell.contains_key(&cell);
        let was_empty = self.empty_zoned_cells.remove(&cell);
        self.cancel_pending(cell);
        if remains_zoned {
            self.empty_zoned_cells.insert(cell);
        }
        had_building || had_pending || was_empty
    }

    fn cancel_pending(&mut self, cell: CellId) {
        if let Some(tick) = self.pending_by_cell.remove(&cell) {
            self.pending_events.remove(&(tick, cell));
        }
    }

    fn schedule(&mut self, cell: CellId, tick: u64) {
        self.cancel_pending(cell);
        self.pending_events.insert((tick, cell));
        self.pending_by_cell.insert(cell, tick);
    }
}

pub(super) struct BuildingPlugin;

impl Plugin for BuildingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<BuildingState>().add_systems(
            FixedUpdate,
            advance_buildings.in_set(SimulationSet::Advance),
        );
    }
}

pub(crate) fn advance_buildings(
    mut state: ResMut<BuildingState>,
    zones: Res<ZoningState>,
    catalog: Option<Res<BuildingCatalog>>,
    clock: Res<SimulationClock>,
    services: Res<ServiceState>,
    mut changed: MessageWriter<CellChanged>,
) {
    let Some(catalog) = catalog else {
        return;
    };
    let tick = clock.tick();

    // Drain only due events. A zero-delay upgrade may enqueue another event for this same tick.
    while let Some((due_tick, cell)) = state.pending_events.iter().next().copied() {
        if due_tick > tick {
            break;
        }
        state.pending_events.remove(&(due_tick, cell));
        state.pending_by_cell.remove(&cell);

        let Some(current) = state.buildings.get(&cell).cloned() else {
            continue;
        };
        match current.stage {
            BuildingStage::Constructing { .. } => {
                let upgrade_after = current.definition.upgrade_after_ticks;
                if let Some(building) = state.buildings.get_mut(&cell) {
                    building.stage = BuildingStage::Occupied;
                }
                changed.write(CellChanged(cell));
                if let Some(delay) = upgrade_after {
                    state.schedule(cell, tick.saturating_add(delay));
                }
            }
            BuildingStage::Occupied => {
                if services.is_enabled() && !services.utilities_satisfied(cell) {
                    state.schedule(cell, tick.saturating_add(100));
                    continue;
                }
                let next_level = current.definition.level.saturating_add(1);
                let Some(next_definition) = catalog
                    .select(
                        current.definition.category,
                        current.definition.density,
                        next_level,
                        cell,
                    )
                    .cloned()
                else {
                    continue;
                };
                let completes_at = tick.saturating_add(next_definition.construction_ticks);
                if let Some(building) = state.buildings.get_mut(&cell) {
                    building.definition = next_definition;
                    building.stage = BuildingStage::Constructing { completes_at };
                }
                state.schedule(cell, completes_at);
                changed.write(CellChanged(cell));
            }
        }
    }

    let to_start = state
        .empty_zoned_cells
        .iter()
        .copied()
        .take(MAX_BUILDINGS_STARTED_PER_TICK)
        .collect::<Vec<_>>();
    for cell in to_start {
        let Some(Zone { category, density }) = zones.zone(cell) else {
            state.empty_zoned_cells.remove(&cell);
            continue;
        };
        let Some(definition) = catalog.select(category, density, 1, cell).cloned() else {
            continue;
        };
        let completes_at = tick.saturating_add(definition.construction_ticks);
        state.empty_zoned_cells.remove(&cell);
        state.buildings.insert(
            cell,
            Building {
                definition,
                stage: BuildingStage::Constructing { completes_at },
            },
        );
        state.schedule(cell, completes_at);
        changed.write(CellChanged(cell));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CATEGORIES: [&str; 3] = ["residential", "commercial", "industrial"];
    const DENSITIES: [&str; 2] = ["low", "high"];

    fn catalog_with_levels(levels: &[u32]) -> String {
        let mut entries = Vec::new();
        for category in CATEGORIES {
            for density in DENSITIES {
                for (index, level) in levels.iter().copied().enumerate() {
                    let upgrade = if index + 1 < levels.len() {
                        "Some(3)"
                    } else {
                        "None"
                    };
                    entries.push(format!(
                        r#"(id: "{category}_{density}_{level}", category: {category}, density: {density}, level: {level}, construction_ticks: 2, upgrade_after_ticks: {upgrade}, capacity: 10)"#
                    ));
                }
            }
        }
        format!(
            "(\n version: 1,\n buildings: [\n  {}\n ],\n)",
            entries.join(",\n  ")
        )
    }

    fn test_catalog() -> BuildingCatalog {
        parse_catalog(&catalog_with_levels(&[1, 2])).unwrap()
    }

    #[test]
    fn shipped_catalog_asset_parses_and_contains_exactly_two_levels_per_pair() {
        let catalog = parse_catalog(include_str!("../../../../assets/buildings/catalog.ron"))
            .expect("shipped catalog must parse");
        assert_eq!(catalog.entries().len(), 12);
        for category in [
            ZoneCategory::Residential,
            ZoneCategory::Commercial,
            ZoneCategory::Industrial,
        ] {
            for density in [ZoneDensity::Low, ZoneDensity::High] {
                assert!(
                    catalog
                        .select(category, density, 1, CellId::new(0, 0))
                        .is_some()
                );
                assert!(
                    catalog
                        .select(category, density, 2, CellId::new(0, 0))
                        .is_some()
                );
                assert!(
                    catalog
                        .select(category, density, 3, CellId::new(0, 0))
                        .is_none()
                );
            }
        }
    }

    #[test]
    fn parser_accepts_any_contiguous_level_sequence_starting_at_one() {
        let catalog = parse_catalog(&catalog_with_levels(&[1, 2, 3])).unwrap();
        assert_eq!(catalog.entries().len(), 18);
        assert!(
            catalog
                .select(
                    ZoneCategory::Residential,
                    ZoneDensity::Low,
                    3,
                    CellId::new(1, -2)
                )
                .is_some()
        );
    }

    #[test]
    fn parser_rejects_unsupported_version_and_unknown_fields() {
        let valid = catalog_with_levels(&[1, 2]);
        assert!(matches!(
            parse_catalog(&valid.replace("version: 1", "version: 2")),
            Err(CatalogError::UnsupportedVersion(2))
        ));
        assert!(matches!(
            parse_catalog(&valid.replace("version: 1", "version: 1, unexpected: true")),
            Err(CatalogError::Parse(_))
        ));
        assert!(matches!(
            parse_catalog(&valid.replacen("capacity: 10", "capacity: 10, unexpected: true", 1)),
            Err(CatalogError::Parse(_))
        ));
    }

    #[test]
    fn parser_rejects_duplicate_ids_zero_values_and_missing_level_one() {
        let valid = catalog_with_levels(&[1, 2]);
        assert!(matches!(
            parse_catalog(&valid.replacen(
                "id: \"commercial_low_1\"",
                "id: \"residential_low_1\"",
                1
            )),
            Err(CatalogError::DuplicateId(_))
        ));
        assert!(matches!(
            parse_catalog(&valid.replacen("construction_ticks: 2", "construction_ticks: 0", 1)),
            Err(CatalogError::ZeroConstructionTicks(_))
        ));
        assert!(matches!(
            parse_catalog(&valid.replacen("capacity: 10", "capacity: 0", 1)),
            Err(CatalogError::ZeroCapacity(_))
        ));
        assert!(matches!(
            parse_catalog(&valid.replacen(
                "category: residential, density: low, level: 1",
                "category: residential, density: low, level: 2",
                1
            )),
            Err(CatalogError::MissingLevelOne {
                category: ZoneCategory::Residential,
                density: ZoneDensity::Low
            })
        ));
    }

    #[test]
    fn parser_rejects_gaps_and_inconsistent_upgrade_schedules() {
        assert!(matches!(
            parse_catalog(&catalog_with_levels(&[1, 3])),
            Err(CatalogError::NonContiguousLevels { .. })
        ));
        let valid = catalog_with_levels(&[1, 2]);
        assert!(matches!(
            parse_catalog(&valid.replacen(
                "upgrade_after_ticks: Some(3)",
                "upgrade_after_ticks: None",
                1
            )),
            Err(CatalogError::UpgradeScheduleMismatch(_))
        ));
        assert!(matches!(
            parse_catalog(&valid.replacen(
                "upgrade_after_ticks: None",
                "upgrade_after_ticks: Some(3)",
                1
            )),
            Err(CatalogError::UpgradeScheduleMismatch(_))
        ));
    }

    #[test]
    fn catalog_selection_is_sorted_by_id_and_deterministic() {
        let catalog = parse_catalog(
            r#"(
                version: 1,
                buildings: [
                    (id: "z_last", category: residential, density: low, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 1),
                    (id: "a_first", category: residential, density: low, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 1),
                    (id: "b_middle", category: residential, density: low, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 1),
                    (id: "commercial", category: commercial, density: low, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 1),
                    (id: "industrial", category: industrial, density: low, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 1),
                    (id: "res_high", category: residential, density: high, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 1),
                    (id: "commercial_high", category: commercial, density: high, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 1),
                    (id: "industrial_high", category: industrial, density: high, level: 1, construction_ticks: 1, upgrade_after_ticks: None, capacity: 1),
                ],
            )"#,
        ).unwrap();
        let first = catalog
            .select(
                ZoneCategory::Residential,
                ZoneDensity::Low,
                1,
                CellId::new(0, 0),
            )
            .unwrap();
        assert_eq!(first.id, "a_first");
    }

    fn lifecycle_app(with_catalog: bool, zone_count: i64) -> App {
        use crate::road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos};
        use crate::zoning::{ZoneCommand, ZoneCommandId};
        use bevy_app::App;

        let mut app = App::new();
        app.add_plugins(crate::SimulationPlugin);
        if with_catalog {
            app.insert_resource(test_catalog());
        }
        app.world_mut()
            .write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(1),
                start: WorldPos::new(-40_000, 0, 0),
                end: WorldPos::new(40_000, 0, 0),
                road_type: RoadTypeId::new(1),
            })
            .expect("road command message resource exists");
        app.world_mut()
            .write_message(ZoneCommand::SetZone {
                id: ZoneCommandId::new(2),
                from: CellId::new(0, 2),
                to: CellId::new(zone_count - 1, 2),
                category: ZoneCategory::Residential,
                density: ZoneDensity::Low,
            })
            .expect("zone command message resource exists");
        app
    }

    fn tick(app: &mut bevy_app::App) {
        app.world_mut().run_schedule(FixedUpdate);
    }

    #[test]
    fn construction_and_upgrade_transitions_happen_on_exact_ticks() {
        let mut app = lifecycle_app(true, 1);
        let cell = CellId::new(0, 2);

        tick(&mut app);
        let state = app.world().resource::<BuildingState>();
        assert_eq!(
            state.building(cell).unwrap().stage(),
            BuildingStage::Constructing { completes_at: 3 }
        );
        assert_eq!(state.pending_events(), &BTreeSet::from([(3, cell)]));

        tick(&mut app);
        assert!(matches!(
            app.world()
                .resource::<BuildingState>()
                .building(cell)
                .unwrap()
                .stage(),
            BuildingStage::Constructing { completes_at: 3 }
        ));

        tick(&mut app);
        let state = app.world().resource::<BuildingState>();
        assert_eq!(
            state.building(cell).unwrap().stage(),
            BuildingStage::Occupied
        );
        assert_eq!(state.pending_events(), &BTreeSet::from([(6, cell)]));

        tick(&mut app);
        tick(&mut app);
        tick(&mut app);
        let state = app.world().resource::<BuildingState>();
        assert_eq!(
            state.building(cell).unwrap().stage(),
            BuildingStage::Constructing { completes_at: 8 }
        );
        assert_eq!(state.building(cell).unwrap().level(), 2);

        tick(&mut app);
        tick(&mut app);
        let state = app.world().resource::<BuildingState>();
        assert_eq!(
            state.building(cell).unwrap().stage(),
            BuildingStage::Occupied
        );
        assert!(state.pending_events().is_empty());
    }

    #[test]
    fn missing_catalog_is_a_safe_noop_and_does_not_panic() {
        let mut app = lifecycle_app(false, 1);
        let cell = CellId::new(0, 2);
        tick(&mut app);

        let state = app.world().resource::<BuildingState>();
        assert!(state.buildings().is_empty());
        assert!(state.pending_events().is_empty());
        assert!(state.empty_zoned_cells().contains(&cell));

        app.insert_resource(test_catalog());
        tick(&mut app);
        assert!(
            app.world()
                .resource::<BuildingState>()
                .building(cell)
                .is_some()
        );
    }

    #[test]
    fn removing_catalog_freezes_existing_construction_until_catalog_returns() {
        let mut app = lifecycle_app(true, 1);
        let cell = CellId::new(0, 2);
        tick(&mut app);
        app.world_mut().remove_resource::<BuildingCatalog>();
        tick(&mut app);
        tick(&mut app);

        let state = app.world().resource::<BuildingState>();
        assert_eq!(
            state.building(cell).unwrap().stage(),
            BuildingStage::Constructing { completes_at: 3 }
        );
        assert_eq!(state.pending_events(), &BTreeSet::from([(3, cell)]));

        app.insert_resource(test_catalog());
        tick(&mut app);
        assert_eq!(
            app.world()
                .resource::<BuildingState>()
                .building(cell)
                .unwrap()
                .stage(),
            BuildingStage::Occupied
        );
    }

    #[test]
    fn pause_freezes_building_progress_but_zone_commands_still_apply() {
        use crate::schedule::{SimulationClock, SimulationRunning};
        let mut app = lifecycle_app(true, 1);
        let cell = CellId::new(0, 2);
        app.world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(false);
        tick(&mut app);

        assert_eq!(app.world().resource::<SimulationClock>().tick(), 0);
        let state = app.world().resource::<BuildingState>();
        assert!(state.buildings().is_empty());
        assert!(state.empty_zoned_cells().contains(&cell));

        app.world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(true);
        tick(&mut app);
        assert_eq!(app.world().resource::<SimulationClock>().tick(), 1);
        assert!(
            app.world()
                .resource::<BuildingState>()
                .building(cell)
                .is_some()
        );
    }

    #[test]
    fn clearing_a_constructing_cell_removes_its_building_and_pending_event() {
        use crate::schedule::SimulationRunning;
        use crate::zoning::{ZoneCommand, ZoneCommandId};

        let mut app = lifecycle_app(true, 1);
        let cell = CellId::new(0, 2);
        tick(&mut app);
        assert!(
            app.world()
                .resource::<BuildingState>()
                .building(cell)
                .is_some()
        );

        app.world_mut()
            .resource_mut::<SimulationRunning>()
            .set_running(false);
        app.world_mut()
            .write_message(ZoneCommand::ClearZone {
                id: ZoneCommandId::new(3),
                from: cell,
                to: cell,
            })
            .expect("zone command message resource exists");
        tick(&mut app);

        let state = app.world().resource::<BuildingState>();
        assert!(state.building(cell).is_none());
        assert!(state.pending_events().is_empty());
        assert!(state.empty_zoned_cells().is_empty());
        assert!(app.world().resource::<ZoningState>().zone(cell).is_none());
    }

    #[test]
    fn only_four_new_buildings_start_per_tick_in_cell_order() {
        let mut app = lifecycle_app(true, 5);
        tick(&mut app);
        let state = app.world().resource::<BuildingState>();
        assert_eq!(state.buildings().len(), 4);
        assert_eq!(
            state.buildings().keys().copied().collect::<Vec<_>>(),
            (0..4).map(|x| CellId::new(x, 2)).collect::<Vec<_>>()
        );
        assert_eq!(
            state.empty_zoned_cells(),
            &BTreeSet::from([CellId::new(4, 2)])
        );

        tick(&mut app);
        assert_eq!(app.world().resource::<BuildingState>().buildings().len(), 5);
    }

    #[test]
    fn road_edit_that_invalidates_a_cell_removes_building_and_pending_event() {
        use crate::road::{RoadCommand, RoadCommandId, RoadTypeId, WorldPos};

        let mut app = lifecycle_app(true, 1);
        let cell = CellId::new(0, 2);
        tick(&mut app);
        assert!(
            app.world()
                .resource::<BuildingState>()
                .building(cell)
                .is_some()
        );

        app.world_mut()
            .write_message(RoadCommand::BuildStraight {
                id: RoadCommandId::new(9),
                start: WorldPos::new(-40_000, 0, 16_000),
                end: WorldPos::new(40_000, 0, 16_000),
                road_type: RoadTypeId::new(1),
            })
            .expect("road command message resource exists");
        tick(&mut app);

        let state = app.world().resource::<BuildingState>();
        assert!(state.building(cell).is_none());
        assert!(state.pending_events().is_empty());
        assert!(!state.empty_zoned_cells().contains(&cell));
        assert!(app.world().resource::<ZoningState>().zone(cell).is_none());
    }

    #[test]
    fn changing_zone_replaces_constructing_building_and_its_event() {
        use crate::zoning::{ZoneCommand, ZoneCommandId};

        let mut app = lifecycle_app(true, 1);
        let cell = CellId::new(0, 2);
        tick(&mut app);
        let old_id = app
            .world()
            .resource::<BuildingState>()
            .building(cell)
            .unwrap()
            .definition()
            .id
            .clone();

        app.world_mut()
            .write_message(ZoneCommand::SetZone {
                id: ZoneCommandId::new(3),
                from: cell,
                to: cell,
                category: ZoneCategory::Commercial,
                density: ZoneDensity::High,
            })
            .expect("zone command message resource exists");
        tick(&mut app);

        let state = app.world().resource::<BuildingState>();
        let building = state.building(cell).unwrap();
        assert_ne!(building.definition().id, old_id);
        assert_eq!(building.definition().category, ZoneCategory::Commercial);
        assert_eq!(building.definition().density, ZoneDensity::High);
        assert_eq!(
            building.stage(),
            BuildingStage::Constructing { completes_at: 4 }
        );
        assert_eq!(state.pending_events(), &BTreeSet::from([(4, cell)]));
    }

    #[test]
    fn identical_command_sequences_replay_all_state_and_outcomes_per_tick() {
        use bevy_ecs::message::Messages;

        type ReplaySnapshot = (
            BuildingState,
            BTreeMap<CellId, Zone>,
            crate::road::RoadNetwork,
            Vec<crate::road::RoadCommandResult>,
            Vec<crate::zoning::ZoneCommandResult>,
            Vec<crate::zoning::CellChanged>,
        );

        fn run_sequence() -> Vec<ReplaySnapshot> {
            let mut app = lifecycle_app(true, 5);
            let mut replay = Vec::new();
            for _ in 0..9 {
                tick(&mut app);
                replay.push((
                    app.world().resource::<BuildingState>().clone(),
                    app.world().resource::<ZoningState>().zones().clone(),
                    app.world().resource::<crate::road::RoadNetwork>().clone(),
                    app.world()
                        .resource::<Messages<crate::road::RoadCommandResult>>()
                        .iter_current_update_messages()
                        .cloned()
                        .collect(),
                    app.world()
                        .resource::<Messages<crate::zoning::ZoneCommandResult>>()
                        .iter_current_update_messages()
                        .cloned()
                        .collect(),
                    app.world()
                        .resource::<Messages<crate::zoning::CellChanged>>()
                        .iter_current_update_messages()
                        .cloned()
                        .collect(),
                ));
            }
            replay
        }

        assert_eq!(run_sequence(), run_sequence());
    }
}
