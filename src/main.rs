//! Bekratos City executable entry point.
//! The binary only wires modules together and hands process startup to the app layer.

mod app;
mod core;
mod presentation;
mod simulation;
mod ui;

fn main() {
    app::run();
}
