//! Touch screens for the Wren dongle.
//!
//! A screen design is a pure function from a [`Cx`] (what the keyboard is
//! doing, what the finger is doing, what time it is) to a [`Scene`] (a flat
//! list of shapes, text, art and touch targets). Everything else is shared:
//! [`Ui`] owns gestures, timers, alerts and the computer switcher, compares
//! each scene with the last one, and paints only the rectangles that changed.
//!
//! To add a design, see `docs/dongle/screens.md`.
#![cfg_attr(not(any(test, feature = "fixtures")), no_std)]
#![forbid(unsafe_code)]

mod art;
mod color;
#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;
mod model;
pub mod panel;
pub mod refresh;
mod scene;
pub mod screens;
mod ui;

pub use art::{Font, Glyph, Mask, Sprite};
pub use color::Color;
pub use model::{
    Battery, HOSTS, Half, Host, HostLink, HostName, LAYERS, LayerName, Model, Mods, Names, Side,
    Status,
};
pub use scene::{Align, Rect, Round, Scene, Target};
pub use screens::{SCREENS, Screen};
pub use ui::{Alert, AlertKind, Command, Cx, Dir, Drag, Ui, View};

/// Width of the panel as mounted (landscape), in pixels.
pub const WIDTH: i16 = 280;
/// Height of the panel as mounted (landscape), in pixels.
pub const HEIGHT: i16 = 240;
/// Radius of the panel's rounded corners, in pixels.
pub const CORNER: i16 = 43;
