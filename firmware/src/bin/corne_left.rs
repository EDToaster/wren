#![no_std]
#![no_main]

use panic_halt as _;

/// USB/BLE host and split central. The dongle feature omits local scanning
/// and host advertising, using both controller connection slots for halves.
#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) -> ! {
    wren_firmware::app::central(spawner).await
}
