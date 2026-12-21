//! Authoritative, data-oriented city simulation.
//! This layer owns domain state and rules; it must not depend on presentation or UI modules.

use bevy::prelude::{App, Plugin};

pub(crate) mod building;
pub(crate) mod citizen;
pub(crate) mod economy;
pub(crate) mod road;
pub(crate) mod service;
pub(crate) mod traffic;
pub(crate) mod transport;
pub(crate) mod utility;
pub(crate) mod zoning;

/// Registers domain plugins. Domain systems will be scheduled here in later milestones.
pub(crate) struct SimulationPlugin;

impl Plugin for SimulationPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            road::RoadPlugin,
            zoning::ZoningPlugin,
            building::BuildingPlugin,
            citizen::CitizenPlugin,
            traffic::TrafficPlugin,
            utility::UtilityPlugin,
            service::ServicePlugin,
            economy::EconomyPlugin,
            transport::TransportPlugin,
        ));
    }
}
