//! One executor per half. BLE handlers, ADC, GPIO, USB and the coordinator
//! are scoped sibling futures; all are cancelled before the controller is dropped.
use crate::{
    ble::{self, BleStack},
    board::corne::{self, MatrixPins},
    coordinator,
    matrix::AsyncMatrix,
    usb,
};
use embassy_executor::Spawner;
use embassy_futures::{
    join::{join, join3},
    select::select,
};
use static_cell::StaticCell;
use wren_core::DynamicConfig;

/// Stack kept powered below `_stack_start`, at least 1.5x the worst case
/// `tools/analyze_firmware.py` finds for the image, rounded up to 4 KiB.
/// Everything between static data and this reservation is powered down.
const CENTRAL_STACK_RESERVE: u32 = if cfg!(feature = "dongle") {
    STACK_RESERVE_DONGLE
} else {
    STACK_RESERVE_CENTRAL
};
// Worst cases at the time of writing: central 40.9 KB, dongle 36.6 KB,
// peripheral 12.4 KB (the 32 KB floor already covers it). Re-run the
// analyzer after any change to the futures in this file.
const STACK_RESERVE_CENTRAL: u32 = 64 * 1024;
const STACK_RESERVE_DONGLE: u32 = 56 * 1024;
const STACK_RESERVE_PERIPHERAL: u32 = 32 * 1024;

async fn radio(stack: &BleStack<'_>) -> ! {
    // A fatal controller transport failure cannot be recovered by re-entering
    // the same runner. Reinitialize hardware instead of silently losing input.
    let _ = stack
        .runner()
        .run_with_handler(&ble::split::ScanHandler)
        .await;
    corne::sys_reset()
}

/// Keep polling radio and connection tasks while the LL termination procedure
/// runs. A dead peer cannot hold either half awake indefinitely.
async fn disconnect(stack: &BleStack<'_>) {
    crate::bus::ADV.sender().send(wren_core::AdvMode::Stopped);
    crate::bus::SCAN.sender().send(wren_core::ScanMode::Stopped);
    let mut count = 0usize;
    for conn in stack.connections() {
        conn.disconnect();
        count += 1;
    }
    let drain = async {
        while count != 0 {
            if matches!(
                crate::bus::EVENTS.receive().await,
                crate::bus::Event::Host(_, false) | crate::bus::Event::Split(_, false)
            ) {
                count -= 1;
            }
        }
    };
    let _ = embassy_time::with_timeout(embassy_time::Duration::from_millis(250), drain).await;
}

/// No await after releasing MPSL: its executor task cannot run again.
async fn shutdown(stack: BleStack<'static>, mut pins: MatrixPins) -> ! {
    #[cfg(feature = "screen")]
    crate::screen::shutdown().await;
    drop(stack); // SoftdeviceController::drop calls sdc_disable()
    // For an explicit SleepNow key, arming HIGH before release would reset
    // immediately in a loop. Wait on PORT (not polling) with the radio off.
    for column in &mut pins.cols {
        column.set_high();
    }
    cortex_m::asm::delay(64 * 6);
    while pins.rows.iter().any(|r| r.is_high()) {
        for row in &mut pins.rows {
            if row.is_high() {
                row.wait_for_low().await;
            }
        }
    }
    // SAFETY: all radio/flash user futures are gone, the SDC is disabled,
    // and this thread never yields back to the executor before System OFF.
    unsafe { nrf_mpsl::raw::mpsl_uninit() };
    corne::enter_system_off(pins)
}

#[cfg(not(feature = "dongle"))]
async fn central_matrix(pins: &mut MatrixPins) -> ! {
    AsyncMatrix::new(pins).run().await
}
#[cfg(feature = "dongle")]
async fn central_matrix(_: &mut MatrixPins) -> ! {
    core::future::pending().await
}

/// A USB-powered dongle has no battery: leave the SAADC off so it neither
/// draws current nor reports a level of its own.
#[cfg(not(feature = "dongle"))]
async fn central_battery(adc: corne::BatteryAdc) -> ! {
    corne::battery(adc).await
}
#[cfg(feature = "dongle")]
async fn central_battery(_: corne::BatteryAdc) -> ! {
    core::future::pending().await
}

pub async fn central(spawner: Spawner) -> ! {
    let mut b = corne::init::<true>(spawner);
    // SAFETY: first thing after init, in thread mode; the reservation is
    // sized from the analyzer's worst case (see the constants above).
    unsafe { corne::guard_ram(CENTRAL_STACK_RESERVE) };
    // Kept out of this future: the config is the largest value at boot.
    static CONFIG: StaticCell<DynamicConfig> = StaticCell::new();
    let cfg = CONFIG.init_with(DynamicConfig::default);
    b.store.lock().await.load_config_into(cfg).await;
    {
        let io = join3(
            join(radio(&b.stack), async {
                ble::prepare_multirole(&b.stack).await;
                #[cfg(not(feature = "dongle"))]
                ble::prime_resolving_list(&b.stack, b.store).await;
                // Built here rather than captured: a captured future is kept
                // twice, once as the capture and once in the join.
                #[cfg(not(feature = "dongle"))]
                join(
                    ble::host_hid::run(&b.stack, b.store),
                    ble::split::central(&b.stack, b.store),
                )
                .await;
                #[cfg(feature = "dongle")]
                ble::split::central(&b.stack, b.store).await;
            }),
            join(central_matrix(&mut b.pins), central_battery(b.adc)),
            join(usb::run(b.usbd, b.mpsl), crate::panic::healthy()),
        );
        select(
            async {
                coordinator::central(cfg, b.store, &b.stack).await;
                disconnect(&b.stack).await;
            },
            io,
        )
        .await;
    }
    shutdown(b.stack, b.pins).await
}

pub async fn peripheral(spawner: Spawner) -> ! {
    let mut b = corne::init::<false>(spawner);
    // SAFETY: first thing after init, in thread mode; the reservation is
    // sized from the analyzer's worst case (see the constants above).
    unsafe { corne::guard_ram(STACK_RESERVE_PERIPHERAL) };
    {
        let mut scanner = AsyncMatrix::new(&mut b.pins);
        let io = join3(
            join(radio(&b.stack), async {
                ble::prepare_peripheral(&b.stack).await;
                ble::split::peripheral(&b.stack, b.store).await;
            }),
            scanner.run(),
            join(corne::battery(b.adc), crate::panic::healthy()),
        );
        select(
            async {
                let exit = coordinator::peripheral().await;
                // Closing the link lets the central release this half's keys
                // now rather than at the supervision timeout.
                disconnect(&b.stack).await;
                if exit == coordinator::PeripheralExit::Bootloader {
                    corne::enter_bootloader();
                }
            },
            io,
        )
        .await;
    }
    shutdown(b.stack, b.pins).await
}
