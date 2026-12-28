//! The screen designs. Each lives in its own folder with its own art.

use crate::{Cx, Scene};

mod hedgerow;
mod pocket_bot;

/// A screen design.
pub trait Screen: Sync {
    /// Shown in the configurator.
    fn name(&self) -> &'static str;
    /// Pages of the computer switcher.
    fn switcher_pages(&self) -> u8 {
        1
    }
    /// Describes the whole picture for `cx`.
    fn draw(&self, cx: &Cx<'_>, s: &mut Scene);
}

/// Every design, in the order the configurator lists them. The position is
/// what gets saved, so add new ones at the end.
pub static SCREENS: &[&dyn Screen] = &[&hedgerow::Hedgerow, &pocket_bot::PocketBot];
