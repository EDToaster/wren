//! Behavior tests of the power management state machine.

use std::vec::Vec;

use wren_protocol::{BATTERY_UNKNOWN, LiveStatus, OutputMode, PowerPolicy, PowerState};

use super::{
    ADV_FAST_WINDOW_MS, ADV_SLOW_WINDOW_MS, ActiveTransport, AdvMode, PowerCommand, PowerManager,
    PowerRole, SCAN_FAST_WINDOW_MS, SCAN_SLOW_WINDOW_MS, SLEEP_ACK_GRACE_MS, ScanMode,
    resolve_output_target,
};

/// The factory policy: short idle 5 s, deep idle 60 s, sleep 1 h, subrates
/// 4 and 16, split -4 dBm, host 0 dBm, battery every 300 s.
const POLICY: PowerPolicy = PowerPolicy::DEFAULT;

const HOUR_MS: u64 = 3_600_000;

use PowerCommand::{
    EnterSystemOff, SampleBattery, SendSplitSleep, SetAdvDuty, SetHostTxPower, SetScanDuty,
    SetSplitSubrate, SetSplitTxPower,
};

/// Ticks `manager` at every deadline up to and including `until_ms` and
/// returns the commands with the time each was emitted.
///
/// Also checks the tickless contract: a deadline is never in the past, and
/// a tick at the deadline always moves it forward.
fn run_until(
    manager: &mut PowerManager,
    policy: &PowerPolicy,
    from_ms: u64,
    until_ms: u64,
) -> Vec<(u64, PowerCommand)> {
    let mut log = Vec::new();
    let mut now = from_ms;
    while let Some(deadline) = manager.next_deadline_ms(policy) {
        if deadline > until_ms {
            break;
        }
        assert!(deadline >= now, "deadline {deadline} is before now {now}");
        now = deadline;
        log.extend(manager.tick(now, policy).into_iter().map(|c| (now, c)));
        assert!(
            manager
                .next_deadline_ms(policy)
                .is_none_or(|next| next > now),
            "tick at {now} left the deadline in place"
        );
    }
    log
}

/// A started central with the split link and a BLE host connected at 0.
fn linked_central() -> PowerManager {
    let mut manager = PowerManager::central(0);
    let _ = manager.start(0, &POLICY);
    let _ = manager.on_split_connected(true, 0, &POLICY);
    let _ = manager.on_host_connected(false, true, 0, &POLICY);
    manager
}

/// Drops the battery samples from a command log.
fn without_battery(log: Vec<(u64, PowerCommand)>) -> Vec<(u64, PowerCommand)> {
    log.into_iter()
        .filter(|(_, command)| *command != SampleBattery)
        .collect()
}

// ---------------------------------------------------------------------
// Startup
// ---------------------------------------------------------------------

#[test]
fn central_startup_configures_the_radio_and_samples_the_battery() {
    let mut manager = PowerManager::central(100);
    assert_eq!(manager.role(), PowerRole::Central);
    assert_eq!(manager.state(), PowerState::Active);
    assert_eq!(
        manager.next_deadline_ms(&POLICY),
        Some(100),
        "asks to be started right away"
    );

    let commands = manager.start(100, &POLICY);
    assert_eq!(
        commands.as_slice(),
        [
            SetSplitTxPower(-4),
            SetHostTxPower(0),
            SetScanDuty(ScanMode::Fast),
            SetAdvDuty(AdvMode::Fast),
            SampleBattery,
        ]
    );
    assert_eq!(manager.scan_mode(), ScanMode::Fast);
    assert_eq!(manager.adv_mode(), AdvMode::Fast);

    // Starting twice does nothing.
    assert!(manager.start(100, &POLICY).is_empty());
    assert_eq!(manager.next_deadline_ms(&POLICY), Some(5_100));
}

#[test]
fn peripheral_startup_only_advertises() {
    let mut manager = PowerManager::peripheral(0);
    assert_eq!(manager.role(), PowerRole::Peripheral);

    let commands = manager.start(0, &POLICY);
    assert_eq!(
        commands.as_slice(),
        [
            SetSplitTxPower(-4),
            SetAdvDuty(AdvMode::Fast),
            SampleBattery
        ]
    );
    assert_eq!(manager.scan_mode(), ScanMode::Stopped);
}

#[test]
fn any_event_starts_the_manager() {
    let mut manager = PowerManager::central(0);
    let commands = manager.on_activity(40, &POLICY);
    assert_eq!(
        commands.as_slice(),
        [
            SetSplitTxPower(-4),
            SetHostTxPower(0),
            SetScanDuty(ScanMode::Fast),
            SetAdvDuty(AdvMode::Fast),
            SampleBattery,
        ]
    );
    assert_eq!(manager.last_activity_ms(), 40);
}

// ---------------------------------------------------------------------
// Tiers and coordinated sleep
// ---------------------------------------------------------------------

#[test]
fn full_lifecycle_from_active_to_system_off() {
    let mut manager = linked_central();
    assert_eq!(manager.state(), PowerState::Active);
    assert_eq!(manager.split_subrate(), 1);

    // Active -> ShortIdle after 5 s.
    assert_eq!(manager.next_deadline_ms(&POLICY), Some(5_000));
    let log = run_until(&mut manager, &POLICY, 0, 5_000);
    assert_eq!(log, [(5_000, SetSplitSubrate(4))]);
    assert_eq!(manager.state(), PowerState::ShortIdle);
    assert_eq!(manager.split_subrate(), 4);

    // ShortIdle -> DeepIdle after 60 s.
    assert_eq!(manager.next_deadline_ms(&POLICY), Some(60_000));
    let log = run_until(&mut manager, &POLICY, 5_000, 60_000);
    assert_eq!(log, [(60_000, SetSplitSubrate(16))]);
    assert_eq!(manager.state(), PowerState::DeepIdle);
    assert_eq!(manager.split_subrate(), 16);

    // DeepIdle for the rest of the hour: only battery samples wake it.
    let log = run_until(&mut manager, &POLICY, 60_000, HOUR_MS - 1);
    assert_eq!(log.len(), 11, "one sample every 300 s");
    for (n, (at, command)) in log.iter().enumerate() {
        assert_eq!(*at, (n as u64 + 1) * 300_000);
        assert_eq!(*command, SampleBattery);
    }
    assert_eq!(manager.state(), PowerState::DeepIdle);
    assert!(!manager.is_sleeping());

    // DeepIdle -> CoordinatedSleep after 1 h: tell the peripheral first.
    assert_eq!(manager.next_deadline_ms(&POLICY), Some(HOUR_MS));
    let commands = manager.tick(HOUR_MS, &POLICY);
    assert_eq!(commands.as_slice(), [SendSplitSleep]);
    assert_eq!(manager.state(), PowerState::CoordinatedSleep);
    assert!(manager.is_sleeping());
    assert!(!manager.is_off());
    assert_eq!(
        manager.next_deadline_ms(&POLICY),
        Some(HOUR_MS + SLEEP_ACK_GRACE_MS)
    );

    // SleepAck -> System OFF.
    let commands = manager.on_sleep_ack(HOUR_MS + 30);
    assert_eq!(commands.as_slice(), [EnterSystemOff]);
    assert!(manager.is_off());
    assert_eq!(manager.state(), PowerState::CoordinatedSleep);

    // Finished: nothing more, ever.
    assert_eq!(manager.next_deadline_ms(&POLICY), None);
    assert!(manager.tick(HOUR_MS + 10_000, &POLICY).is_empty());
    assert!(manager.on_activity(HOUR_MS + 10_000, &POLICY).is_empty());
    assert!(manager.on_sleep_ack(HOUR_MS + 10_000).is_empty());
    assert!(manager.request_sleep_now(HOUR_MS + 10_000).is_empty());
    assert!(
        manager
            .on_split_connected(false, HOUR_MS + 10_000, &POLICY)
            .is_empty()
    );
    assert!(
        manager
            .on_host_connected(true, false, HOUR_MS + 10_000, &POLICY)
            .is_empty()
    );
}

#[test]
fn sleep_stops_advertising_before_system_off() {
    // No BLE host and a short sleep timeout: the central is still
    // advertising when the timeout is reached, and must stop first.
    let mut manager = PowerManager::central(0);
    let _ = manager.start(0, &POLICY);
    let _ = manager.on_split_connected(true, 0, &POLICY);
    let policy = PowerPolicy {
        short_idle_ms: 1_000,
        deep_idle_ms: 2_000,
        sleep_timeout_ms: 10_000,
        ..POLICY
    };

    let log = without_battery(run_until(&mut manager, &policy, 0, 10_000));
    assert_eq!(
        log,
        [
            (1_000, SetSplitSubrate(4)),
            (2_000, SetSplitSubrate(16)),
            (10_000, SetAdvDuty(AdvMode::Stopped)),
            (10_000, SendSplitSleep),
        ]
    );
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
}

#[test]
fn missing_sleep_ack_times_out_after_the_grace_period() {
    let mut manager = linked_central();
    let _ = run_until(&mut manager, &POLICY, 0, HOUR_MS);
    assert!(manager.is_sleeping());

    // Nothing happens before the grace period is over.
    let almost = HOUR_MS + SLEEP_ACK_GRACE_MS - 1;
    assert!(manager.tick(almost, &POLICY).is_empty());
    // Activity cannot cancel a sleep that the peripheral was told about.
    assert!(manager.on_activity(almost, &POLICY).is_empty());
    assert!(manager.is_sleeping());

    let commands = manager.tick(HOUR_MS + SLEEP_ACK_GRACE_MS, &POLICY);
    assert_eq!(commands.as_slice(), [EnterSystemOff]);
    assert_eq!(manager.next_deadline_ms(&POLICY), None);
    // A late acknowledgement changes nothing.
    assert!(manager.on_sleep_ack(HOUR_MS + 900).is_empty());
}

#[test]
fn split_link_loss_while_waiting_for_the_ack_enters_system_off() {
    let mut manager = linked_central();
    let _ = run_until(&mut manager, &POLICY, 0, HOUR_MS);

    let commands = manager.on_split_connected(false, HOUR_MS + 100, &POLICY);
    assert_eq!(commands.as_slice(), [EnterSystemOff]);
    assert!(manager.is_off());
}

#[test]
fn central_without_split_link_sleeps_without_asking() {
    let mut manager = PowerManager::central(0);
    let _ = manager.start(0, &POLICY);
    let _ = manager.on_host_connected(false, true, 0, &POLICY);

    let log = without_battery(run_until(&mut manager, &POLICY, 0, HOUR_MS));
    assert_eq!(
        log,
        [
            // The peripheral never showed up: scanning backs off and stops.
            (SCAN_FAST_WINDOW_MS, SetScanDuty(ScanMode::Slow)),
            (
                SCAN_FAST_WINDOW_MS + SCAN_SLOW_WINDOW_MS,
                SetScanDuty(ScanMode::Stopped)
            ),
            // No subrate commands without a split link, and no handshake.
            (HOUR_MS, EnterSystemOff),
        ]
    );
    assert!(manager.is_off());
}

#[test]
fn activity_wakes_back_to_active_with_subrate_one() {
    let mut manager = linked_central();
    let _ = run_until(&mut manager, &POLICY, 0, 100_000);
    assert_eq!(manager.state(), PowerState::DeepIdle);
    assert_eq!(manager.split_subrate(), 16);

    let commands = manager.on_activity(100_000, &POLICY);
    assert_eq!(commands.as_slice(), [SetSplitSubrate(1)]);
    assert_eq!(manager.state(), PowerState::Active);
    assert_eq!(manager.split_subrate(), 1);
    assert_eq!(manager.last_activity_ms(), 100_000);

    // More typing costs nothing.
    assert!(manager.on_activity(100_050, &POLICY).is_empty());
    assert!(manager.on_activity(100_100, &POLICY).is_empty());

    // The idle timers restart from the last activity.
    assert_eq!(manager.next_deadline_ms(&POLICY), Some(105_100));
    let commands = manager.tick(105_100, &POLICY);
    assert_eq!(commands.as_slice(), [SetSplitSubrate(4)]);

    // Waking from ShortIdle works the same way.
    let commands = manager.on_activity(106_000, &POLICY);
    assert_eq!(commands.as_slice(), [SetSplitSubrate(1)]);
}

#[test]
fn activity_postpones_sleep() {
    let mut manager = linked_central();
    let _ = run_until(&mut manager, &POLICY, 0, HOUR_MS - 1);
    let _ = manager.on_activity(HOUR_MS - 1, &POLICY);

    let log = without_battery(run_until(&mut manager, &POLICY, HOUR_MS, 2 * HOUR_MS - 2));
    assert_eq!(
        log,
        [
            (HOUR_MS - 1 + 5_000, SetSplitSubrate(4)),
            (HOUR_MS - 1 + 60_000, SetSplitSubrate(16)),
        ]
    );
    let commands = manager.tick(2 * HOUR_MS - 1, &POLICY);
    assert_eq!(commands.as_slice(), [SendSplitSleep]);
}

#[test]
fn sleep_timeout_zero_disables_sleep() {
    let policy = PowerPolicy {
        sleep_timeout_ms: 0,
        ..POLICY
    };
    assert!(!policy.sleep_enabled());
    let mut manager = linked_central();

    // A week of idling.
    let week_ms = 7 * 24 * HOUR_MS;
    let log = without_battery(run_until(&mut manager, &policy, 0, week_ms));
    assert_eq!(
        log,
        [(5_000, SetSplitSubrate(4)), (60_000, SetSplitSubrate(16))]
    );
    assert_eq!(manager.state(), PowerState::DeepIdle);
    assert!(!manager.is_sleeping());

    // An explicit request still sleeps.
    let commands = manager.request_sleep_now(week_ms);
    assert_eq!(commands.as_slice(), [SendSplitSleep]);
}

#[test]
fn usb_power_blocks_the_sleep_timer_but_not_the_idle_tiers() {
    let mut manager = linked_central();
    let _ = manager.on_host_connected(true, true, 0, &POLICY);

    let log = without_battery(run_until(&mut manager, &POLICY, 0, 3 * HOUR_MS));
    assert_eq!(
        log,
        [(5_000, SetSplitSubrate(4)), (60_000, SetSplitSubrate(16))]
    );
    assert_eq!(manager.state(), PowerState::DeepIdle);

    // Unplugging counts as activity: a fresh hour starts.
    let commands = manager.on_host_connected(false, true, 3 * HOUR_MS, &POLICY);
    assert_eq!(commands.as_slice(), [SetSplitSubrate(1)]);
    assert_eq!(manager.state(), PowerState::Active);
    let log = without_battery(run_until(&mut manager, &POLICY, 3 * HOUR_MS, 4 * HOUR_MS));
    assert_eq!(log.last(), Some(&(4 * HOUR_MS, SendSplitSleep)));
}

#[test]
fn request_sleep_now_sleeps_at_once() {
    // With a split link: handshake first.
    let mut manager = linked_central();
    let commands = manager.request_sleep_now(1_000);
    assert_eq!(commands.as_slice(), [SendSplitSleep]);
    assert_eq!(manager.state(), PowerState::CoordinatedSleep);
    assert_eq!(
        manager.next_deadline_ms(&POLICY),
        Some(1_000 + SLEEP_ACK_GRACE_MS)
    );
    // Asking again while waiting does not repeat the command.
    assert!(manager.request_sleep_now(1_100).is_empty());
    let commands = manager.on_sleep_ack(1_200);
    assert_eq!(commands.as_slice(), [EnterSystemOff]);

    // Without one: stop the radio and go.
    let mut manager = PowerManager::central(0);
    let _ = manager.start(0, &POLICY);
    let commands = manager.request_sleep_now(1_000);
    assert_eq!(
        commands.as_slice(),
        [
            SetScanDuty(ScanMode::Stopped),
            SetAdvDuty(AdvMode::Stopped),
            EnterSystemOff
        ]
    );
    assert_eq!(manager.next_deadline_ms(&POLICY), None);

    // Even before the manager was started.
    let mut manager = PowerManager::central(0);
    let commands = manager.request_sleep_now(0);
    assert_eq!(commands.as_slice(), [EnterSystemOff]);
}

// ---------------------------------------------------------------------
// Scan and advertising backoff
// ---------------------------------------------------------------------

#[test]
fn scan_backoff_stops_instead_of_scanning_forever() {
    let policy = PowerPolicy {
        sleep_timeout_ms: 0,
        ..POLICY
    };
    let mut manager = PowerManager::central(0);
    let _ = manager.start(0, &policy);
    // A host is connected, so only the scan for the peripheral is running.
    let commands = manager.on_host_connected(false, true, 0, &policy);
    assert_eq!(
        commands.as_slice(),
        [SetHostTxPower(0), SetAdvDuty(AdvMode::Stopped)]
    );

    let day_ms = 24 * HOUR_MS;
    let log = without_battery(run_until(&mut manager, &policy, 0, day_ms));
    assert_eq!(
        log,
        [
            (SCAN_FAST_WINDOW_MS, SetScanDuty(ScanMode::Slow)),
            (
                SCAN_FAST_WINDOW_MS + SCAN_SLOW_WINDOW_MS,
                SetScanDuty(ScanMode::Stopped)
            ),
        ]
    );
    assert_eq!(manager.scan_mode(), ScanMode::Stopped);

    // A local keypress re-arms the scan from the fast stage.
    let commands = manager.on_activity(day_ms, &policy);
    assert_eq!(commands.as_slice(), [SetScanDuty(ScanMode::Fast)]);
    // Typing on does not keep pushing the fast window out.
    assert!(manager.on_activity(day_ms + 10_000, &policy).is_empty());
    let commands = manager.tick(day_ms + SCAN_FAST_WINDOW_MS, &policy);
    assert!(commands.contains(&SetScanDuty(ScanMode::Slow)));

    // A keypress during the slow stage goes back to fast as well.
    let commands = manager.on_activity(day_ms + 100_000, &policy);
    assert_eq!(commands.as_slice(), [SetScanDuty(ScanMode::Fast)]);

    // Finding the peripheral stops the scan and sets up the link.
    let commands = manager.on_split_connected(true, day_ms + 101_000, &policy);
    assert_eq!(
        commands.as_slice(),
        [
            SetSplitTxPower(-4),
            SetScanDuty(ScanMode::Stopped),
            SetSplitSubrate(1),
        ]
    );
    assert!(manager.split_connected());

    // Losing it starts the scan again.
    let commands = manager.on_split_connected(false, day_ms + 200_000, &policy);
    assert_eq!(commands.as_slice(), [SetScanDuty(ScanMode::Fast)]);
    assert_eq!(manager.split_subrate(), 1);
}

#[test]
fn late_tick_skips_straight_to_the_current_backoff_stage() {
    let policy = PowerPolicy {
        sleep_timeout_ms: 0,
        ..POLICY
    };
    let mut manager = PowerManager::central(0);
    let _ = manager.start(0, &policy);

    // One tick long after both windows ended: a single command per radio
    // activity, straight to stopped.
    let commands = manager.tick(10 * HOUR_MS, &policy);
    assert_eq!(
        commands.as_slice(),
        [
            SetScanDuty(ScanMode::Stopped),
            SetAdvDuty(AdvMode::Stopped),
            SampleBattery
        ]
    );
}

#[test]
fn advertising_backoff_stops_instead_of_advertising_forever() {
    let policy = PowerPolicy {
        sleep_timeout_ms: 0,
        ..POLICY
    };
    let mut manager = PowerManager::central(0);
    let _ = manager.start(0, &policy);
    let _ = manager.on_split_connected(true, 0, &policy);

    let day_ms = 24 * HOUR_MS;
    let log = without_battery(run_until(&mut manager, &policy, 0, day_ms));
    assert_eq!(
        log,
        [
            (5_000, SetSplitSubrate(4)),
            (ADV_FAST_WINDOW_MS, SetAdvDuty(AdvMode::Slow)),
            (60_000, SetSplitSubrate(16)),
            (
                ADV_FAST_WINDOW_MS + ADV_SLOW_WINDOW_MS,
                SetAdvDuty(AdvMode::Stopped)
            ),
        ]
    );
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);

    // A keypress re-arms advertising (and wakes the split link).
    let commands = manager.on_activity(day_ms, &policy);
    assert_eq!(
        commands.as_slice(),
        [SetAdvDuty(AdvMode::Fast), SetSplitSubrate(1)]
    );

    // A host connects: advertising stops and its TX power is applied.
    let commands = manager.on_host_connected(false, true, day_ms + 2_000, &policy);
    assert_eq!(
        commands.as_slice(),
        [SetHostTxPower(0), SetAdvDuty(AdvMode::Stopped)]
    );
    assert!(manager.ble_connected());
    // While connected, typing does not start advertising.
    assert!(manager.on_activity(day_ms + 3_000, &policy).is_empty());

    // The host disconnects: advertise again, without counting as activity.
    let commands = manager.on_host_connected(false, false, day_ms + 4_000, &policy);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
    assert_eq!(manager.last_activity_ms(), day_ms + 3_000);
}

#[test]
fn suggested_radio_parameters() {
    assert_eq!(ScanMode::Fast.duty_percent(), 20);
    assert_eq!(ScanMode::Slow.duty_percent(), 5);
    assert_eq!(ScanMode::Stopped.duty_percent(), 0);
    assert_eq!(AdvMode::Fast.interval_ms(), Some(100));
    assert_eq!(AdvMode::Slow.interval_ms(), Some(1_000));
    assert_eq!(AdvMode::Stopped.interval_ms(), None);
    assert_eq!(ScanMode::default(), ScanMode::Stopped);
    assert_eq!(AdvMode::default(), AdvMode::Stopped);
}

// ---------------------------------------------------------------------
// Battery, policy changes
// ---------------------------------------------------------------------

#[test]
fn battery_is_sampled_every_interval_and_not_while_sleeping() {
    let policy = PowerPolicy {
        battery_report_interval_s: 60,
        sleep_timeout_ms: 600_000,
        ..POLICY
    };
    let mut manager = linked_central();

    let log = run_until(&mut manager, &policy, 0, 2 * HOUR_MS);
    let samples: Vec<u64> = log
        .iter()
        .filter(|(_, command)| *command == SampleBattery)
        .map(|(at, _)| *at)
        .collect();
    // The startup sample was taken by `linked_central`. Samples continue
    // every minute until sleep begins at 600 s.
    assert_eq!(
        samples,
        [
            60_000, 120_000, 180_000, 240_000, 300_000, 360_000, 420_000, 480_000, 540_000
        ]
    );
    assert_eq!(
        log.last(),
        Some(&(600_000 + SLEEP_ACK_GRACE_MS, EnterSystemOff))
    );
}

#[test]
fn zero_battery_interval_disables_sampling_without_spinning() {
    let policy = PowerPolicy {
        battery_report_interval_s: 0,
        sleep_timeout_ms: 0,
        ..POLICY
    };
    let mut manager = PowerManager::central(0);
    let commands = manager.start(0, &policy);
    assert!(!commands.contains(&SampleBattery));

    let log = run_until(&mut manager, &policy, 0, 24 * HOUR_MS);
    assert!(log.iter().all(|(_, command)| *command != SampleBattery));
    assert_eq!(manager.next_deadline_ms(&policy), None);
}

#[test]
fn policy_change_is_applied_live() {
    let mut manager = linked_central();
    let _ = run_until(&mut manager, &POLICY, 0, 10_000);
    assert_eq!(manager.split_subrate(), 4);

    // Unchanged policy: nothing to do.
    assert!(manager.apply_policy(10_000, &POLICY).is_empty());

    let policy = PowerPolicy {
        short_idle_subrate: 6,
        split_tx_power_dbm: 0,
        host_tx_power_dbm: -8,
        ..POLICY
    };
    let commands = manager.apply_policy(10_000, &policy);
    assert_eq!(
        commands.as_slice(),
        [SetSplitTxPower(0), SetHostTxPower(-8), SetSplitSubrate(6)]
    );

    // Shorter idle thresholds take effect at once, too.
    let policy = PowerPolicy {
        deep_idle_ms: 8_000,
        ..policy
    };
    let commands = manager.apply_policy(10_000, &policy);
    assert_eq!(commands.as_slice(), [SetSplitSubrate(16)]);
    assert_eq!(manager.state(), PowerState::DeepIdle);

    // And longer ones as well.
    let commands = manager.apply_policy(10_000, &POLICY);
    assert_eq!(
        commands.as_slice(),
        [SetSplitTxPower(-4), SetHostTxPower(0), SetSplitSubrate(4)]
    );
    assert_eq!(manager.state(), PowerState::ShortIdle);
    assert_eq!(manager.next_deadline_ms(&POLICY), Some(60_000));
}

// ---------------------------------------------------------------------
// Peripheral
// ---------------------------------------------------------------------

#[test]
fn peripheral_follows_the_central_into_sleep() {
    let mut manager = PowerManager::peripheral(0);
    let _ = manager.start(0, &POLICY);
    let commands = manager.on_split_connected(true, 500, &POLICY);
    assert_eq!(
        commands.as_slice(),
        [SetSplitTxPower(-4), SetAdvDuty(AdvMode::Stopped)]
    );

    // While linked it tracks the tiers but commands no subrate and never
    // sleeps on its own timer.
    let log = without_battery(run_until(&mut manager, &POLICY, 500, 5 * HOUR_MS));
    assert!(log.is_empty(), "{log:?}");
    assert_eq!(manager.state(), PowerState::DeepIdle);
    assert_eq!(manager.split_subrate(), 1);

    // The central's `EnterSleep` arrives: no handshake of its own.
    let commands = manager.request_sleep_now(5 * HOUR_MS);
    assert_eq!(commands.as_slice(), [EnterSystemOff]);
    assert!(manager.is_off());
}

#[test]
fn peripheral_without_central_tries_to_reconnect_before_sleeping() {
    let mut manager = PowerManager::peripheral(0);
    let _ = manager.start(0, &POLICY);
    let _ = manager.on_split_connected(true, 0, &POLICY);
    let _ = run_until(&mut manager, &POLICY, 0, 2 * HOUR_MS);

    // The central vanishes after two idle hours. The sleep timeout is long
    // past, but the peripheral first advertises through its backoff.
    let lost_at = 2 * HOUR_MS + 1_000;
    let commands = manager.on_split_connected(false, lost_at, &POLICY);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);

    let log = without_battery(run_until(&mut manager, &POLICY, lost_at, 3 * HOUR_MS));
    assert_eq!(
        log,
        [
            (lost_at + ADV_FAST_WINDOW_MS, SetAdvDuty(AdvMode::Slow)),
            (
                lost_at + ADV_FAST_WINDOW_MS + ADV_SLOW_WINDOW_MS,
                SetAdvDuty(AdvMode::Stopped)
            ),
            (
                lost_at + ADV_FAST_WINDOW_MS + ADV_SLOW_WINDOW_MS,
                EnterSystemOff
            ),
        ]
    );
}

#[test]
fn peripheral_that_never_connects_sleeps_after_the_timeout() {
    let mut manager = PowerManager::peripheral(0);
    let log = without_battery(run_until(&mut manager, &POLICY, 0, 2 * HOUR_MS));
    assert_eq!(
        log,
        [
            (0, SetSplitTxPower(-4)),
            (0, SetAdvDuty(AdvMode::Fast)),
            (ADV_FAST_WINDOW_MS, SetAdvDuty(AdvMode::Slow)),
            (
                ADV_FAST_WINDOW_MS + ADV_SLOW_WINDOW_MS,
                SetAdvDuty(AdvMode::Stopped)
            ),
            (HOUR_MS, EnterSystemOff),
        ]
    );
}

#[test]
fn peripheral_keypress_restarts_advertising() {
    let policy = PowerPolicy {
        sleep_timeout_ms: 0,
        ..POLICY
    };
    let mut manager = PowerManager::peripheral(0);
    let _ = run_until(&mut manager, &policy, 0, HOUR_MS);
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);

    let commands = manager.on_activity(HOUR_MS, &policy);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
    // Host link reports are recorded but drive nothing on the peripheral.
    assert!(
        manager
            .on_host_connected(false, true, HOUR_MS + 1, &policy)
            .is_empty()
    );
    assert_eq!(manager.adv_mode(), AdvMode::Fast);
}

// ---------------------------------------------------------------------
// Output selection and status
// ---------------------------------------------------------------------

#[test]
fn output_target_resolution() {
    use ActiveTransport as To;
    use OutputMode::Auto;

    // (mode, usb connected, ble connected) -> transport
    let cases = [
        (Auto, false, false, To::None),
        (Auto, true, false, To::Usb),
        (Auto, false, true, To::Ble),
        (Auto, true, true, To::Usb),
        (OutputMode::Usb, false, false, To::None),
        (OutputMode::Usb, true, false, To::Usb),
        (OutputMode::Usb, false, true, To::None),
        (OutputMode::Usb, true, true, To::Usb),
        (OutputMode::Ble, false, false, To::None),
        (OutputMode::Ble, true, false, To::None),
        (OutputMode::Ble, false, true, To::Ble),
        (OutputMode::Ble, true, true, To::Ble),
    ];
    for (mode, usb, ble, expected) in cases {
        assert_eq!(
            resolve_output_target(mode, usb, ble),
            expected,
            "{mode:?} usb={usb} ble={ble}"
        );
    }
    assert_eq!(ActiveTransport::default(), To::None);
}

#[test]
fn output_mode_toggle_switches_between_usb_and_ble() {
    let mut manager = PowerManager::central(0);
    let _ = manager.on_host_connected(true, true, 0, &POLICY);
    assert_eq!(manager.output_mode(), OutputMode::Auto);
    assert_eq!(manager.active_transport(), ActiveTransport::Usb);
    assert!(manager.usb_connected());

    // Auto currently means USB, so the toggle selects BLE, then USB again.
    assert_eq!(manager.toggle_output_mode(), OutputMode::Ble);
    assert_eq!(manager.active_transport(), ActiveTransport::Ble);
    assert_eq!(manager.toggle_output_mode(), OutputMode::Usb);
    assert_eq!(manager.active_transport(), ActiveTransport::Usb);

    manager.set_output_mode(OutputMode::Auto);
    assert_eq!(manager.output_mode(), OutputMode::Auto);

    // With only BLE connected, Auto means BLE and the toggle selects USB,
    // which has nothing to send to.
    let _ = manager.on_host_connected(false, true, 10, &POLICY);
    assert_eq!(manager.active_transport(), ActiveTransport::Ble);
    assert_eq!(manager.toggle_output_mode(), OutputMode::Usb);
    assert_eq!(manager.active_transport(), ActiveTransport::None);
    assert_eq!(manager.toggle_output_mode(), OutputMode::Ble);
    assert_eq!(manager.active_transport(), ActiveTransport::Ble);
}

#[test]
fn fill_status_reports_the_live_state() {
    let mut status = LiveStatus {
        power_state: PowerState::Active,
        output_mode: OutputMode::Auto,
        usb_connected: false,
        ble_connected: false,
        active_bt_profile: 3,
        split_connected: false,
        active_layer_mask: 0b101,
        central_battery_pct: 87,
        peripheral_battery_pct: BATTERY_UNKNOWN,
        split_subrate_factor: 1,
        config_dirty: true,
    };

    let mut manager = linked_central();
    manager.set_output_mode(OutputMode::Ble);
    let _ = run_until(&mut manager, &POLICY, 0, 60_000);
    manager.fill_status(&mut status);

    assert_eq!(
        status,
        LiveStatus {
            power_state: PowerState::DeepIdle,
            output_mode: OutputMode::Ble,
            usb_connected: false,
            ble_connected: true,
            split_connected: true,
            split_subrate_factor: 16,
            // Not the power manager's business: left alone.
            active_bt_profile: 3,
            active_layer_mask: 0b101,
            central_battery_pct: 87,
            peripheral_battery_pct: BATTERY_UNKNOWN,
            config_dirty: true,
        }
    );
}
