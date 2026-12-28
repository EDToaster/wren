//! Compile the copyable example without adding it to the device registry.
use wren_ui::*;

#[path = "../../../docs/dongle/template/mod.rs"]
mod template;

const _: &dyn Screen = &template::Starter;
