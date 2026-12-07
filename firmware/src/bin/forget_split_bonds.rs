#![no_std]
#![no_main]

use panic_halt as _;

/// Explicit opt-in local recovery. A reset without replacing this image
/// repeats the operation and returns to the UF2 loader, never to pairing.
#[embassy_executor::main]
async fn main(spawner: embassy_executor::Spawner) -> ! {
    wren_firmware::board::corne::forget_split_bonds(spawner).await
}
