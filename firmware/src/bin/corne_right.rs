#![no_std]
#![no_main]

use panic_halt as _;

/// Mirrored matrix and bonded split peripheral; no USB or host HID service.
#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) -> ! {
    wren_firmware::app::peripheral(spawner).await
}
