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
use embassy_nrf::{Peri, peripherals};

async fn radio(stack: &BleStack<'_>) -> ! {
    // A fatal controller transport failure cannot be recovered by re-entering
    // the same runner. Reinitialize hardware instead of silently losing input.
    let _ = stack
        .runner()
        .run_with_handler(&ble::split::ScanHandler)
        .await;
    cortex_m::peripheral::SCB::sys_reset()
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
async fn central_battery(adc: Peri<'_, peripherals::SAADC>) -> ! {
    corne::battery(adc).await
}
#[cfg(feature = "dongle")]
async fn central_battery(_: Peri<'_, peripherals::SAADC>) -> ! {
    core::future::pending().await
}

pub async fn central(spawner: Spawner) -> ! {
    let mut b = corne::init::<true>(spawner);
    let cfg = b.store.lock().await.load_config().await;
    {
        let host = async {
            #[cfg(not(feature = "dongle"))]
            ble::host_hid::run(&b.stack, b.store).await;
            #[cfg(feature = "dongle")]
            core::future::pending::<()>().await;
        };
        let io = join3(
            join(radio(&b.stack), async {
                ble::prepare_multirole(&b.stack).await;
                join(host, ble::split::central(&b.stack, b.store)).await;
            }),
            join(central_matrix(&mut b.pins), central_battery(b.adc)),
            usb::run(b.usbd, b.mpsl),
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
    {
        let mut scanner = AsyncMatrix::new(&mut b.pins);
        let io = join3(
            join(radio(&b.stack), ble::split::peripheral(&b.stack, b.store)),
            scanner.run(),
            corne::battery(b.adc),
        );
        select(
            async {
                coordinator::peripheral().await;
                disconnect(&b.stack).await;
            },
            io,
        )
        .await;
    }
    shutdown(b.stack, b.pins).await
}
