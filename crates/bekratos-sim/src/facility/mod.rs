//! Road-connected facility placement and strict M3 facility catalog.

use std::collections::BTreeMap;

use bevy_app::{App, FixedUpdate, Plugin};
use bevy_ecs::change_detection::DetectChanges;
use bevy_ecs::message::{Message, MessageReader, MessageWriter, Messages};
use bevy_ecs::prelude::{Res, ResMut, Resource};
use bevy_ecs::schedule::IntoScheduleConfigs;
use serde::Deserialize;

use crate::{
    road::RoadNetwork,
    schedule::SimulationSet,
    zoning::{CellChanged, CellId, ZoningState, can_zone},
};

const CATALOG_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FacilityKind {
    Electricity,
    Water,
    Sewage,
    Waste,
    Police,
    Fire,
    Health,
    Education,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FacilityDefinition {
    pub id: String,
    pub kind: FacilityKind,
    pub capacity: u64,
    pub range_mm: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UtilityDemand {
    pub category: crate::zoning::ZoneCategory,
    pub density: crate::zoning::ZoneDensity,
    pub level: u32,
    pub electricity: u64,
    pub water: u64,
    pub sewage: u64,
    pub waste: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogDocument {
    version: u32,
    facilities: Vec<FacilityDefinition>,
    demands: Vec<UtilityDemand>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FacilityCatalogError {
    Parse(String),
    UnsupportedVersion(u32),
    EmptyFacilities,
    EmptyDemands,
    DuplicateFacilityId(String),
    ZeroCapacity(String),
    InvalidRange(String),
    DuplicateDemand {
        category: crate::zoning::ZoneCategory,
        density: crate::zoning::ZoneDensity,
        level: u32,
    },
    ZeroLevel,
    MissingDemand {
        category: crate::zoning::ZoneCategory,
        density: crate::zoning::ZoneDensity,
        level: u32,
    },
}

impl std::fmt::Display for FacilityCatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(message) => write!(f, "RON parse error: {message}"),
            Self::UnsupportedVersion(version) => write!(f, "unsupported facilities catalog version {version}"),
            Self::EmptyFacilities => f.write_str("facilities catalog contains no facilities"),
            Self::EmptyDemands => f.write_str("facilities catalog contains no demand rows"),
            Self::DuplicateFacilityId(id) => write!(f, "duplicate facility id '{id}'"),
            Self::ZeroCapacity(id) => write!(f, "facility '{id}' has zero capacity"),
            Self::InvalidRange(id) => write!(f, "service facility '{id}' must have positive range_mm"),
            Self::DuplicateDemand { category, density, level } => {
                write!(f, "duplicate demand row for {category:?}/{density:?}/level {level}")
            }
            Self::ZeroLevel => f.write_str("demand level must be at least 1"),
            Self::MissingDemand { category, density, level } => {
                write!(f, "missing demand row for {category:?}/{density:?}/level {level}")
            }
        }
    }
}

impl std::error::Error for FacilityCatalogError {}

#[derive(Resource, Debug, Clone)]
pub struct FacilityCatalog {
    facilities: BTreeMap<String, FacilityDefinition>,
    demands: BTreeMap<(crate::zoning::ZoneCategory, crate::zoning::ZoneDensity, u32), UtilityDemand>,
}

impl FacilityCatalog {
    pub fn facilities(&self) -> &BTreeMap<String, FacilityDefinition> {
        &self.facilities
    }

    pub fn definition(&self, id: &str) -> Option<&FacilityDefinition> {
        self.facilities.get(id)
    }

    pub fn demand(
        &self,
        category: crate::zoning::ZoneCategory,
        density: crate::zoning::ZoneDensity,
        level: u32,
    ) -> Option<&UtilityDemand> {
        self.demands.get(&(category, density, level))
    }

    pub fn validate_for_buildings(
        &self,
        buildings: &crate::building::BuildingCatalog,
    ) -> Result<(), FacilityCatalogError> {
        for definition in buildings.entries() {
            let key = (definition.category, definition.density, definition.level);
            if !self.demands.contains_key(&key) {
                return Err(FacilityCatalogError::MissingDemand {
                    category: definition.category,
                    density: definition.density,
                    level: definition.level,
                });
            }
        }
        Ok(())
    }
}

pub fn parse_facility_catalog(source: &str) -> Result<FacilityCatalog, FacilityCatalogError> {
    let document: CatalogDocument =
        ron::from_str(source).map_err(|error| FacilityCatalogError::Parse(error.to_string()))?;
    if document.version != CATALOG_VERSION {
        return Err(FacilityCatalogError::UnsupportedVersion(document.version));
    }
    if document.facilities.is_empty() {
        return Err(FacilityCatalogError::EmptyFacilities);
    }
    if document.demands.is_empty() {
        return Err(FacilityCatalogError::EmptyDemands);
    }

    let mut facilities = BTreeMap::new();
    for definition in document.facilities {
        if definition.capacity == 0 {
            return Err(FacilityCatalogError::ZeroCapacity(definition.id));
        }
        let is_service = matches!(
            definition.kind,
            FacilityKind::Police | FacilityKind::Fire | FacilityKind::Health | FacilityKind::Education
        );
        if is_service && !definition.range_mm.is_some_and(|range| range > 0) {
            return Err(FacilityCatalogError::InvalidRange(definition.id));
        }
        let id = definition.id.clone();
        if facilities.insert(id.clone(), definition).is_some() {
            return Err(FacilityCatalogError::DuplicateFacilityId(id));
        }
    }

    let mut demands = BTreeMap::new();
    for demand in document.demands {
        if demand.level == 0 {
            return Err(FacilityCatalogError::ZeroLevel);
        }
        let key = (demand.category, demand.density, demand.level);
        if demands.insert(key, demand.clone()).is_some() {
            return Err(FacilityCatalogError::DuplicateDemand {
                category: demand.category,
                density: demand.density,
                level: demand.level,
            });
        }
    }
    Ok(FacilityCatalog { facilities, demands })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facility {
    definition_id: String,
}

impl Facility {
    pub fn definition_id(&self) -> &str {
        &self.definition_id
    }
}

#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct FacilityState {
    facilities: BTreeMap<CellId, Facility>,
}

impl FacilityState {
    pub fn facilities(&self) -> &BTreeMap<CellId, Facility> {
        &self.facilities
    }

    pub fn facility(&self, cell: CellId) -> Option<&Facility> {
        self.facilities.get(&cell)
    }

    pub fn contains(&self, cell: CellId) -> bool {
        self.facilities.contains_key(&cell)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FacilityCommandId(u64);

impl FacilityCommandId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub enum FacilityCommand {
    Place { id: FacilityCommandId, cell: CellId, definition_id: String },
    Remove { id: FacilityCommandId, cell: CellId },
}

impl FacilityCommand {
    pub const fn id(&self) -> FacilityCommandId {
        match self {
            Self::Place { id, .. } | Self::Remove { id, .. } => *id,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacilityCommandError {
    UnknownDefinition,
    OutsideWorld,
    NotZoneable,
    CellIsZoned,
    Occupied,
    MissingFacility,
}

#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct FacilityCommandResult {
    pub command_id: FacilityCommandId,
    pub result: Result<(), FacilityCommandError>,
}

pub(super) struct FacilityPlugin;

impl Plugin for FacilityPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<FacilityState>()
            .init_resource::<Messages<FacilityCommand>>()
            .add_message::<FacilityCommandResult>()
            .add_systems(
                FixedUpdate,
                (
                    apply_facility_commands
                        .after(crate::zoning::process_zone_commands),
                    update_facility_command_messages,
                )
                    .chain()
                    .in_set(SimulationSet::ApplyCommands),
            );
    }
}

fn update_facility_command_messages(mut messages: ResMut<Messages<FacilityCommand>>) {
    messages.update();
}

fn apply_facility_commands(
    mut commands: MessageReader<FacilityCommand>,
    mut results: MessageWriter<FacilityCommandResult>,
    catalog: Option<Res<FacilityCatalog>>,
    roads: Res<RoadNetwork>,
    zones: Res<ZoningState>,
    mut state: ResMut<FacilityState>,
    mut changed: MessageWriter<CellChanged>,
) {
    if roads.is_changed() {
        let invalid = state
            .facilities
            .keys()
            .copied()
            .filter(|cell| !can_zone(*cell, &roads))
            .collect::<Vec<_>>();
        for cell in invalid {
            state.facilities.remove(&cell);
            changed.write(CellChanged(cell));
        }
    }

    for command in commands.read() {
        let result = match command {
            FacilityCommand::Place { cell, definition_id, .. } => {
                if catalog.as_ref().and_then(|value| value.definition(definition_id)).is_none() {
                    Err(FacilityCommandError::UnknownDefinition)
                } else if !cell.is_within_world_bounds() {
                    Err(FacilityCommandError::OutsideWorld)
                } else if !can_zone(*cell, &roads) {
                    Err(FacilityCommandError::NotZoneable)
                } else if zones.zone(*cell).is_some() {
                    Err(FacilityCommandError::CellIsZoned)
                } else if state.contains(*cell) {
                    Err(FacilityCommandError::Occupied)
                } else {
                    state.facilities.insert(*cell, Facility { definition_id: definition_id.clone() });
                    changed.write(CellChanged(*cell));
                    Ok(())
                }
            }
            FacilityCommand::Remove { cell, .. } => {
                if state.facilities.remove(cell).is_some() {
                    changed.write(CellChanged(*cell));
                    Ok(())
                } else {
                    Err(FacilityCommandError::MissingFacility)
                }
            }
        };
        results.write(FacilityCommandResult { command_id: command.id(), result });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_catalog_is_strict_and_covers_every_building_definition() {
        let facilities = parse_facility_catalog(include_str!("../../../../assets/services/facilities.ron"))
            .expect("shipped facility catalog parses");
        let buildings = crate::building::parse_catalog(include_str!("../../../../assets/buildings/catalog.ron"))
            .expect("shipped building catalog parses");
        facilities.validate_for_buildings(&buildings).unwrap();
        assert_eq!(facilities.facilities().len(), 8);
        assert_eq!(facilities.demands.len(), 12);
    }

    #[test]
    fn catalog_parser_rejects_unknown_fields_and_duplicate_ids() {
        let valid = r#"(
            version: 1,
            facilities: [
                (id: "power", kind: electricity, capacity: 100, range_mm: None),
                (id: "police", kind: police, capacity: 10, range_mm: Some(24000)),
            ],
            demands: [
                (category: residential, density: low, level: 1, electricity: 1, water: 1, sewage: 1, waste: 1),
            ],
        )"#;
        assert_eq!(parse_facility_catalog(valid).unwrap().facilities().len(), 2);
        assert!(matches!(
            parse_facility_catalog(&valid.replace("version: 1", "version: 1, unexpected: true")),
            Err(FacilityCatalogError::Parse(_))
        ));
        assert!(matches!(
            parse_facility_catalog(&valid.replace("id: \"police\"", "id: \"power\"")),
            Err(FacilityCatalogError::DuplicateFacilityId(_))
        ));
    }
}
