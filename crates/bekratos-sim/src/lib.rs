//! Authoritative city simulation crate.
//!
//! This crate intentionally depends only on Bevy's app, ECS, and time foundations.
//! It does not depend on the Bevy umbrella crate, rendering, presentation, or UI layers.

#![forbid(unsafe_code)]

use bevy_app::{App, Plugin};

pub mod building;
pub mod citizen;
pub mod economy;
pub mod facility;
pub mod persistence;
pub mod road;
pub mod schedule;
pub mod service;
pub mod traffic;
pub mod transport;
pub mod utility;
pub mod zoning;

/// Composes the domain plugins without depending on rendering or UI.
pub struct SimulationPlugin;

impl Plugin for SimulationPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins((
            schedule::SchedulePlugin,
            road::RoadPlugin,
            zoning::ZoningPlugin,
            building::BuildingPlugin,
            facility::FacilityPlugin,
            citizen::CitizenPlugin,
            traffic::TrafficPlugin,
            utility::UtilityPlugin,
            service::ServicePlugin,
            economy::EconomyPlugin,
            transport::TransportPlugin,
        ));
    }
}
