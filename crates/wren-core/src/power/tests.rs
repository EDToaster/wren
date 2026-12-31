//! Behavior tests of the power management state machine.

use std::vec::Vec;

use wren_protocol::{
    BATTERY_UNKNOWN, DonglePower, LiveStatus, OutputMode, PowerPolicy, PowerState,
};

use super::{
    ADV_BURST_WINDOW_MS, ADV_FAST_WINDOW_MS, ADV_SLOW_WINDOW_MS, ActiveTransport, AdvMode,
    MAX_SLEEP_ACK_GRACE_MS, PowerCommand, PowerManager, PowerRole, SCAN_FAST_WINDOW_MS,
    SCAN_SLOW_WINDOW_MS, SLEEP_ACK_GRACE_MS, ScanMode, resolve_output_target, sleep_ack_grace_ms,
};

const HOUR_MS: u64 = 3_600_000;

/// Explicit intervals for the simulated timelines below (independent of factory tuning).
const POLICY: PowerPolicy = PowerPolicy {
    short_idle_ms: 5_000,
    deep_idle_ms: 60_000,
    sleep_timeout_ms: HOUR_MS as u32,
    ..PowerPolicy::DEFAULT
};

/// The sleep acknowledgement grace for [`POLICY`].
const GRACE: u64 = sleep_ack_grace_ms(&POLICY);

#[test]
fn read_residency_mid_tier_without_double_counting_or_waking() {
    use PowerState::*;
    let mut time = super::PowerResidency::new(Active, 100);
    assert_eq!(time.snapshot(150), (50, 0, 0));
    time.on_state_change(ShortIdle, 200);
    time.on_state_change(DeepIdle, 500);
    time.on_state_change(CoordinatedSleep, 600);
    assert_eq!(time.snapshot(5_000), (100, 300, 100));
    time.on_state_change(Active, 6_000);
    assert_eq!(time.snapshot(5_999), (100, 300, 100));
    assert_eq!(time.snapshot(6_050), (150, 300, 100));
    assert_eq!(time.snapshot(u64::MAX), (u32::MAX, 300, 100));
}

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
    assert_eq!(commands.as_slice(), [SetSplitSubrate(1), SendSplitSleep]);
    assert_eq!(manager.state(), PowerState::CoordinatedSleep);
    assert!(manager.is_sleeping());
    assert!(!manager.is_off());
    assert_eq!(manager.next_deadline_ms(&POLICY), Some(HOUR_MS + GRACE));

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
            (10_000, SetSplitSubrate(1)),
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
    let almost = HOUR_MS + GRACE - 1;
    assert!(manager.tick(almost, &POLICY).is_empty());
    // Activity cannot cancel a sleep that the peripheral was told about.
    assert!(manager.on_activity(almost, &POLICY).is_empty());
    assert!(manager.is_sleeping());

    let commands = manager.tick(HOUR_MS + GRACE, &POLICY);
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
    assert_eq!(commands.as_slice(), [SetSplitSubrate(1), SendSplitSleep]);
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
    assert_eq!(commands.as_slice(), [SetSplitSubrate(1), SendSplitSleep]);
}

#[test]
fn zero_skips_a_tier() {
    let policy = PowerPolicy {
        short_idle_ms: 0,
        ..POLICY
    };
    let mut manager = linked_central();
    assert!(manager.tick(59_999, &policy).is_empty());
    assert_eq!(manager.state(), PowerState::Active);
    let _ = manager.tick(60_000, &policy);
    assert_eq!(manager.state(), PowerState::DeepIdle);

    let policy = PowerPolicy {
        deep_idle_ms: 0,
        ..POLICY
    };
    let mut manager = linked_central();
    let _ = run_until(&mut manager, &policy, 0, HOUR_MS - 1);
    assert_eq!(manager.state(), PowerState::ShortIdle);
}

#[test]
fn a_dongle_with_every_tier_off_stays_active_without_waking_for_them() {
    let policy = DonglePower::DEFAULT.over(&POLICY);
    let mut manager = linked_central();
    let log = without_battery(run_until(&mut manager, &policy, 0, 48 * HOUR_MS));
    assert_eq!(log, []);
    assert_eq!(manager.state(), PowerState::Active);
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
    assert_eq!(manager.next_deadline_ms(&POLICY), Some(1_000 + GRACE));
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

    // A keypress after the cooldown starts a bounded low-duty probe.
    let commands = manager.on_activity(day_ms, &policy);
    assert_eq!(commands.as_slice(), [SetScanDuty(ScanMode::Slow)]);
    assert!(manager.on_activity(day_ms + 10_000, &policy).is_empty());
    let commands = manager.tick(day_ms + 30_000, &policy);
    assert!(commands.contains(&SetScanDuty(ScanMode::Stopped)));

    // Cooldown does not prevent explicit recovery on USB attach.
    assert!(manager.on_activity(day_ms + 99_999, &policy).is_empty());
    let commands = manager.on_host_connected(true, true, day_ms + 100_000, &policy);
    assert!(commands.contains(&SetScanDuty(ScanMode::Fast)));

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
fn continuously_typing_with_peer_absent_only_gets_bounded_probes() {
    let mut manager = linked_central();
    let _ = manager.on_split_connected(false, 10, &POLICY);
    let mut changes = Vec::new();
    for now in (10..=1_000_010).step_by(50) {
        for cmd in manager.on_activity(now, &POLICY) {
            if let SetScanDuty(mode) = cmd {
                changes.push((now, mode));
            }
        }
    }
    assert_eq!(
        changes,
        [
            (30_010, ScanMode::Slow),
            (330_010, ScanMode::Stopped),
            (630_010, ScanMode::Slow),
            (660_010, ScanMode::Stopped),
            (960_010, ScanMode::Slow),
            (990_010, ScanMode::Stopped),
        ]
    );
}

#[test]
fn a_rearmed_scan_starts_over_at_once_even_in_the_cooldown() {
    let mut manager = linked_central();
    let _ = manager.on_split_connected(false, 10, &POLICY);
    let _ = manager.tick(330_010, &POLICY);
    assert_eq!(manager.scan_mode(), ScanMode::Stopped);
    // Too soon for activity to start a probe.
    assert!(manager.on_activity(400_000, &POLICY).is_empty());
    let commands = manager.rearm_scan(400_000, &POLICY);
    assert_eq!(commands.as_slice(), [SetScanDuty(ScanMode::Fast)]);
    // Then the usual backoff.
    let commands = manager.tick(430_000, &POLICY);
    assert!(commands.contains(&SetScanDuty(ScanMode::Slow)));
}

#[test]
fn a_rearmed_scan_leaves_a_linked_peer_alone() {
    let mut manager = linked_central();
    assert!(manager.rearm_scan(1_000, &POLICY).is_empty());
    assert_eq!(manager.scan_mode(), ScanMode::Stopped);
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

// ---------------------------------------------------------------------
// Advertising control for several BLE hosts
// ---------------------------------------------------------------------

/// A policy that never sleeps, so the backoff can run to its end.
const NO_SLEEP: PowerPolicy = PowerPolicy {
    sleep_timeout_ms: 0,
    ..POLICY
};

/// A started central with the split link up and no BLE host, at 0. It
/// scans nothing and advertises `Fast`.
fn hostless_central() -> PowerManager {
    let mut manager = PowerManager::central(0);
    let _ = manager.start(0, &NO_SLEEP);
    let _ = manager.on_split_connected(true, 0, &NO_SLEEP);
    assert_eq!(manager.adv_mode(), AdvMode::Fast);
    assert_eq!(manager.scan_mode(), ScanMode::Stopped);
    assert!(!manager.adv_suppressed());
    manager
}

/// The advertising commands of a log.
fn adv_changes(log: &[(u64, PowerCommand)]) -> Vec<(u64, AdvMode)> {
    log.iter()
        .filter_map(|&(at, command)| match command {
            SetAdvDuty(mode) => Some((at, mode)),
            _ => None,
        })
        .collect()
}

#[test]
fn suppressing_stops_advertising_at_once() {
    let mut manager = hostless_central();

    let commands = manager.set_adv_suppressed(true, 1_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Stopped)]);
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(manager.adv_suppressed());
    // It is no activity.
    assert_eq!(manager.last_activity_ms(), 0);

    // Suppressing again changes nothing.
    assert!(
        manager
            .set_adv_suppressed(true, 1_500, &NO_SLEEP)
            .is_empty()
    );
    assert!(manager.adv_suppressed());

    // It also stops advertising that had already slowed down.
    let mut manager = hostless_central();
    let log = run_until(&mut manager, &NO_SLEEP, 0, ADV_FAST_WINDOW_MS);
    assert_eq!(adv_changes(&log), [(ADV_FAST_WINDOW_MS, AdvMode::Slow)]);
    let commands = manager.set_adv_suppressed(true, ADV_FAST_WINDOW_MS + 1, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Stopped)]);
}

#[test]
fn suppressed_advertising_is_not_restarted_by_activity() {
    let mut manager = hostless_central();
    let _ = manager.set_adv_suppressed(true, 1_000, &NO_SLEEP);

    // Typing right away, and typing after a long idle time.
    assert!(manager.on_activity(2_000, &NO_SLEEP).is_empty());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);

    let day_ms = 24 * HOUR_MS;
    let log = run_until(&mut manager, &NO_SLEEP, 2_000, day_ms);
    assert_eq!(adv_changes(&log), [], "the backoff has nothing to do");
    let commands = manager.on_activity(day_ms, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetSplitSubrate(1)]);
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert_eq!(manager.last_activity_ms(), day_ms);

    // Plugging USB in or out counts as activity, and does not restart it
    // either.
    let commands = manager.on_host_connected(true, false, day_ms + 1_000, &NO_SLEEP);
    assert!(!commands.iter().any(|c| matches!(c, SetAdvDuty(_))));
    let commands = manager.on_host_connected(false, false, day_ms + 2_000, &NO_SLEEP);
    assert!(!commands.iter().any(|c| matches!(c, SetAdvDuty(_))));
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(manager.adv_suppressed());
}

#[test]
fn suppressed_advertising_is_not_restarted_by_a_lost_host() {
    let mut manager = hostless_central();
    let _ = manager.set_adv_suppressed(true, 1_000, &NO_SLEEP);

    // Reporting "still disconnected" does nothing.
    assert!(
        manager
            .on_host_connected(false, false, 2_000, &NO_SLEEP)
            .is_empty()
    );
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);

    // The host comes back by itself and is lost again: without the
    // suppression this would advertise `Fast`.
    let commands = manager.on_host_connected(false, true, 3_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetHostTxPower(0)]);
    assert!(manager.adv_suppressed(), "connecting does not lift it");
    let commands = manager.on_host_connected(false, false, 4_000, &NO_SLEEP);
    assert!(commands.is_empty());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(!manager.ble_connected());

    // Nor by typing afterwards, nor by waiting.
    assert!(manager.on_activity(4_500, &NO_SLEEP).is_empty());
    let log = run_until(&mut manager, &NO_SLEEP, 4_500, HOUR_MS);
    assert_eq!(adv_changes(&log), []);
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
}

#[test]
fn lifting_the_suppression_advertises_fast_without_a_host() {
    let mut manager = hostless_central();
    let _ = manager.set_adv_suppressed(true, 1_000, &NO_SLEEP);
    let _ = run_until(&mut manager, &NO_SLEEP, 1_000, 50_000);

    let commands = manager.set_adv_suppressed(false, 50_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
    assert_eq!(manager.adv_mode(), AdvMode::Fast);
    assert!(!manager.adv_suppressed());
    assert_eq!(manager.last_activity_ms(), 0, "it is no activity");

    // The backoff starts over from that moment.
    let log = run_until(&mut manager, &NO_SLEEP, 50_000, HOUR_MS);
    assert_eq!(
        adv_changes(&log),
        [
            (50_000 + ADV_FAST_WINDOW_MS, AdvMode::Slow),
            (
                50_000 + ADV_FAST_WINDOW_MS + ADV_SLOW_WINDOW_MS,
                AdvMode::Stopped
            ),
        ]
    );

    // And activity and a lost host restart advertising as before.
    let commands = manager.on_activity(HOUR_MS, &NO_SLEEP);
    assert_eq!(
        commands.as_slice(),
        [SetAdvDuty(AdvMode::Fast), SetSplitSubrate(1)]
    );
    let commands = manager.on_host_connected(false, true, HOUR_MS + 1_000, &NO_SLEEP);
    assert_eq!(
        commands.as_slice(),
        [SetHostTxPower(0), SetAdvDuty(AdvMode::Stopped)]
    );
    let commands = manager.on_host_connected(false, false, HOUR_MS + 2_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
}

#[test]
fn lifting_the_suppression_keeps_advertising_stopped_with_a_host() {
    // Suppressed while the active profile is connected.
    let mut manager = linked_central();
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(manager.set_adv_suppressed(true, 1_000, &POLICY).is_empty());
    assert!(manager.adv_suppressed());

    let commands = manager.set_adv_suppressed(false, 2_000, &POLICY);
    assert!(commands.is_empty());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(!manager.adv_suppressed());
    assert!(manager.ble_connected());

    // Suppressed without a host, which then connects before the
    // suppression is lifted.
    let mut manager = hostless_central();
    let _ = manager.set_adv_suppressed(true, 1_000, &NO_SLEEP);
    let _ = manager.on_host_connected(false, true, 2_000, &NO_SLEEP);
    let commands = manager.set_adv_suppressed(false, 3_000, &NO_SLEEP);
    assert!(commands.is_empty());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(!manager.adv_suppressed());

    // Once it is lifted, losing that host advertises again.
    let commands = manager.on_host_connected(false, false, 4_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
}

#[test]
fn rearm_restarts_fast_advertising_after_the_backoff_slowed_down() {
    let mut manager = hostless_central();
    let log = run_until(&mut manager, &NO_SLEEP, 0, 100_000);
    assert_eq!(adv_changes(&log), [(ADV_FAST_WINDOW_MS, AdvMode::Slow)]);
    assert_eq!(manager.adv_mode(), AdvMode::Slow);

    let commands = manager.rearm_advertising(100_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
    assert_eq!(manager.adv_mode(), AdvMode::Fast);
    assert_eq!(manager.last_activity_ms(), 0, "it is no activity");

    // A fresh, full window.
    let log = run_until(&mut manager, &NO_SLEEP, 100_000, HOUR_MS);
    assert_eq!(
        adv_changes(&log),
        [
            (100_000 + ADV_FAST_WINDOW_MS, AdvMode::Slow),
            (
                100_000 + ADV_FAST_WINDOW_MS + ADV_SLOW_WINDOW_MS,
                AdvMode::Stopped
            ),
        ]
    );
}

#[test]
fn rearm_restarts_fast_advertising_after_the_backoff_stopped() {
    let mut manager = hostless_central();
    let log = run_until(&mut manager, &NO_SLEEP, 0, HOUR_MS);
    assert_eq!(
        adv_changes(&log),
        [
            (ADV_FAST_WINDOW_MS, AdvMode::Slow),
            (ADV_FAST_WINDOW_MS + ADV_SLOW_WINDOW_MS, AdvMode::Stopped),
        ]
    );
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);

    let commands = manager.rearm_advertising(HOUR_MS, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
    assert_eq!(manager.adv_mode(), AdvMode::Fast);
    assert_eq!(
        manager.next_deadline_ms(&NO_SLEEP),
        Some(HOUR_MS + ADV_FAST_WINDOW_MS)
    );
}

#[test]
fn rearm_extends_a_fast_window_that_is_still_running() {
    let mut manager = hostless_central();
    let _ = run_until(&mut manager, &NO_SLEEP, 0, 20_000);
    assert_eq!(manager.adv_mode(), AdvMode::Fast);

    // Nothing to command, but the 30 s count from now.
    assert!(manager.rearm_advertising(20_000, &NO_SLEEP).is_empty());
    let log = run_until(&mut manager, &NO_SLEEP, 20_000, 100_000);
    assert_eq!(
        adv_changes(&log),
        [(20_000 + ADV_FAST_WINDOW_MS, AdvMode::Slow)]
    );
}

#[test]
fn rearm_lifts_the_suppression() {
    let mut manager = hostless_central();
    let _ = manager.set_adv_suppressed(true, 1_000, &NO_SLEEP);
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);

    let commands = manager.rearm_advertising(2_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
    assert!(!manager.adv_suppressed());

    // Advertising behaves as if it had never been suppressed.
    let log = run_until(&mut manager, &NO_SLEEP, 2_000, HOUR_MS);
    assert_eq!(
        adv_changes(&log),
        [
            (2_000 + ADV_FAST_WINDOW_MS, AdvMode::Slow),
            (
                2_000 + ADV_FAST_WINDOW_MS + ADV_SLOW_WINDOW_MS,
                AdvMode::Stopped
            ),
        ]
    );
    let commands = manager.on_activity(HOUR_MS, &NO_SLEEP);
    assert_eq!(
        commands.as_slice(),
        [SetAdvDuty(AdvMode::Fast), SetSplitSubrate(1)]
    );
}

#[test]
fn rearm_does_not_advertise_while_a_host_is_connected() {
    let mut manager = linked_central();
    assert!(manager.rearm_advertising(1_000, &POLICY).is_empty());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);

    // It still lifts a suppression, so that losing the host advertises.
    let _ = manager.set_adv_suppressed(true, 2_000, &POLICY);
    assert!(manager.rearm_advertising(3_000, &POLICY).is_empty());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(!manager.adv_suppressed());
    assert!(manager.ble_connected());

    let log = run_until(&mut manager, &POLICY, 3_000, 10 * 60_000);
    assert_eq!(adv_changes(&log), []);

    let commands = manager.on_host_connected(false, false, 10 * 60_000, &POLICY);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
}

#[test]
fn switching_between_disconnected_profiles_restarts_the_fast_window() {
    // Profile 0 is the active one and never connects: its advertising
    // slows down.
    let mut manager = hostless_central();
    let _ = run_until(&mut manager, &NO_SLEEP, 0, 60_000);
    assert_eq!(manager.adv_mode(), AdvMode::Slow);

    // The user selects profile 1, also disconnected. The link state does
    // not change, so only the re-arm restarts advertising.
    assert!(
        manager
            .on_host_connected(false, false, 60_000, &NO_SLEEP)
            .is_empty()
    );
    let commands = manager.rearm_advertising(60_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);

    // Profile 1 is disconnected on purpose ...
    let commands = manager.set_adv_suppressed(true, 70_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Stopped)]);
    // ... and tapping its select key again advertises for it.
    let commands = manager.rearm_advertising(80_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
    assert!(!manager.adv_suppressed());

    // Selecting profile 2, which is connected in the background, stops
    // advertising and does not start it again.
    let commands = manager.on_host_connected(false, true, 90_000, &NO_SLEEP);
    assert_eq!(
        commands.as_slice(),
        [SetHostTxPower(0), SetAdvDuty(AdvMode::Stopped)]
    );
    assert!(manager.rearm_advertising(90_000, &NO_SLEEP).is_empty());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
}

#[test]
fn suppression_does_not_affect_the_split_scan() {
    // A central without peripheral and without host scans and advertises.
    let mut manager = PowerManager::central(0);
    let _ = manager.start(0, &NO_SLEEP);
    assert_eq!(manager.scan_mode(), ScanMode::Fast);

    let commands = manager.set_adv_suppressed(true, 1_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Stopped)]);
    assert_eq!(manager.scan_mode(), ScanMode::Fast);

    // The scan backs off on its own schedule, counted from the start.
    let log = without_battery(run_until(&mut manager, &NO_SLEEP, 1_000, HOUR_MS));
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

    // Activity restarts the scan, and only the scan.
    let commands = manager.on_activity(HOUR_MS, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetScanDuty(ScanMode::Slow)]);
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);

    // The split link coming and going drives the scan as usual.
    let commands = manager.on_split_connected(true, HOUR_MS + 1_000, &NO_SLEEP);
    assert!(commands.contains(&SetScanDuty(ScanMode::Stopped)));
    assert!(!commands.iter().any(|c| matches!(c, SetAdvDuty(_))));
    let commands = manager.on_split_connected(false, HOUR_MS + 2_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetScanDuty(ScanMode::Fast)]);
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);

    // Lifting the suppression, either way, leaves the scan window alone.
    let commands = manager.set_adv_suppressed(false, HOUR_MS + 10_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
    let _ = manager.set_adv_suppressed(true, HOUR_MS + 11_000, &NO_SLEEP);
    let commands = manager.rearm_advertising(HOUR_MS + 12_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
    assert_eq!(manager.scan_mode(), ScanMode::Fast);
    assert_eq!(
        manager.next_deadline_ms(&NO_SLEEP),
        Some(HOUR_MS + 2_000 + SCAN_FAST_WINDOW_MS),
        "the scan window still counts from the link loss"
    );
}

#[test]
fn suppression_has_no_effect_on_the_peripheral() {
    let mut manager = PowerManager::peripheral(0);
    let _ = manager.start(0, &NO_SLEEP);
    assert_eq!(manager.adv_mode(), AdvMode::Fast);

    // The flag is recorded, but the peripheral keeps advertising for the
    // central, with an unchanged window.
    assert!(
        manager
            .set_adv_suppressed(true, 1_000, &NO_SLEEP)
            .is_empty()
    );
    assert!(manager.adv_suppressed());
    assert_eq!(manager.adv_mode(), AdvMode::Fast);
    assert_eq!(manager.scan_mode(), ScanMode::Stopped);

    let log = run_until(&mut manager, &NO_SLEEP, 1_000, HOUR_MS);
    assert_eq!(
        adv_changes(&log),
        [
            (ADV_FAST_WINDOW_MS, AdvMode::Slow),
            (ADV_FAST_WINDOW_MS + ADV_SLOW_WINDOW_MS, AdvMode::Stopped),
        ]
    );

    // A keypress restarts it although the flag is set.
    let commands = manager.on_activity(HOUR_MS, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);

    // So does losing the central.
    let commands = manager.on_split_connected(true, HOUR_MS + 1_000, &NO_SLEEP);
    assert!(commands.contains(&SetAdvDuty(AdvMode::Stopped)));
    let commands = manager.on_split_connected(false, HOUR_MS + 2_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
    assert!(manager.adv_suppressed());

    // Lifting it, either way, neither starts nor restarts anything.
    let _ = run_until(&mut manager, &NO_SLEEP, HOUR_MS + 2_000, 2 * HOUR_MS);
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(
        manager
            .set_adv_suppressed(false, 2 * HOUR_MS, &NO_SLEEP)
            .is_empty()
    );
    assert!(!manager.adv_suppressed());
    assert!(manager.rearm_advertising(2 * HOUR_MS, &NO_SLEEP).is_empty());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);

    // While the central is connected, they do not make it advertise.
    let mut manager = PowerManager::peripheral(0);
    let _ = manager.start(0, &NO_SLEEP);
    let _ = manager.on_split_connected(true, 100, &NO_SLEEP);
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(manager.set_adv_suppressed(false, 200, &NO_SLEEP).is_empty());
    assert!(manager.rearm_advertising(300, &NO_SLEEP).is_empty());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
}

#[test]
fn suppressing_before_the_first_event_starts_without_advertising() {
    let mut manager = PowerManager::central(0);
    let commands = manager.set_adv_suppressed(true, 40, &POLICY);
    assert_eq!(
        commands.as_slice(),
        [
            SetSplitTxPower(-4),
            SetHostTxPower(0),
            SetScanDuty(ScanMode::Fast),
            SampleBattery,
        ]
    );
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(manager.adv_suppressed());

    // The re-arm starts a manager as well.
    let mut manager = PowerManager::central(0);
    let commands = manager.rearm_advertising(40, &POLICY);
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
    assert_eq!(
        manager.next_deadline_ms(&POLICY),
        Some(5_000),
        "neither call is activity"
    );
}

#[test]
fn advertising_control_does_nothing_once_asleep() {
    // Waiting for the peripheral's sleep acknowledgement: the flag is
    // recorded, but the radio stays as the sleep entry left it.
    let mut manager = PowerManager::central(0);
    let _ = manager.start(0, &POLICY);
    let _ = manager.on_split_connected(true, 0, &POLICY);
    let _ = run_until(&mut manager, &POLICY, 0, HOUR_MS);
    assert!(manager.is_sleeping());
    assert!(!manager.is_off());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);

    assert!(manager.rearm_advertising(HOUR_MS + 1, &POLICY).is_empty());
    assert!(
        manager
            .set_adv_suppressed(false, HOUR_MS + 2, &POLICY)
            .is_empty()
    );
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(
        manager
            .set_adv_suppressed(true, HOUR_MS + 3, &POLICY)
            .is_empty()
    );
    assert!(manager.adv_suppressed());
    assert!(manager.is_sleeping());

    // The grace period still ends on time, and afterwards nothing is
    // recorded any more.
    let commands = manager.set_adv_suppressed(false, HOUR_MS + GRACE, &POLICY);
    assert_eq!(commands.as_slice(), [EnterSystemOff]);
    assert!(manager.is_off());
    assert!(!manager.adv_suppressed());

    assert!(
        manager
            .set_adv_suppressed(true, HOUR_MS + 1_000, &POLICY)
            .is_empty()
    );
    assert!(!manager.adv_suppressed(), "off: not recorded");
    assert!(
        manager
            .rearm_advertising(HOUR_MS + 2_000, &POLICY)
            .is_empty()
    );
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert_eq!(manager.next_deadline_ms(&POLICY), None);
}

#[test]
fn suppressed_advertising_stays_off_through_sleep_entry() {
    // Nothing to stop when the sleep timeout is reached.
    let policy = PowerPolicy {
        short_idle_ms: 1_000,
        deep_idle_ms: 2_000,
        sleep_timeout_ms: 10_000,
        ..POLICY
    };
    let mut manager = PowerManager::central(0);
    let _ = manager.start(0, &policy);
    let _ = manager.on_split_connected(true, 0, &policy);
    let _ = manager.set_adv_suppressed(true, 500, &policy);

    let log = without_battery(run_until(&mut manager, &policy, 500, 10_000));
    assert_eq!(
        log,
        [
            (1_000, SetSplitSubrate(4)),
            (2_000, SetSplitSubrate(16)),
            (10_000, SetSplitSubrate(1)),
            (10_000, SendSplitSleep),
        ]
    );
}

#[test]
fn suggested_radio_parameters() {
    assert_eq!(ScanMode::Fast.duty_percent(), 20);
    assert_eq!(ScanMode::Slow.duty_percent(), 5);
    assert_eq!(ScanMode::Stopped.duty_percent(), 0);
    assert_eq!(AdvMode::Burst.interval_ms(), Some(20));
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
    assert_eq!(log.last(), Some(&(600_000 + GRACE, EnterSystemOff)));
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

#[test]
fn sleep_ack_grace_covers_three_deep_idle_windows_within_bounds() {
    let with = |deep_idle_subrate| PowerPolicy {
        deep_idle_subrate,
        ..POLICY
    };
    // 15 ms x 16 x (latency 4 + 1) = 1.2 s per window.
    assert_eq!(sleep_ack_grace_ms(&with(16)), 3_600);
    assert_eq!(sleep_ack_grace_ms(&with(1)), SLEEP_ACK_GRACE_MS);
    assert_eq!(sleep_ack_grace_ms(&with(500)), MAX_SLEEP_ACK_GRACE_MS);
}

#[test]
fn entering_sleep_from_deep_idle_wakes_the_split_link_first() {
    let mut manager = PowerManager::central(0);
    manager.on_split_connected(true, 0, &POLICY);
    manager.tick(0, &POLICY);
    let deep = manager.next_deadline_ms(&POLICY).unwrap();
    let mut now = deep;
    let mut commands = Vec::new();
    while commands.iter().all(|c| *c != PowerCommand::SendSplitSleep) {
        commands = manager.tick(now, &POLICY).to_vec();
        now = manager.next_deadline_ms(&POLICY).unwrap();
    }
    let wake = commands
        .iter()
        .position(|c| *c == PowerCommand::SetSplitSubrate(1));
    let sleep = commands
        .iter()
        .position(|c| *c == PowerCommand::SendSplitSleep);
    assert!(wake.is_some() && wake < sleep, "{commands:?}");
}

// ---------------------------------------------------------------------
// Advertising bursts after waking and on a profile switch
// ---------------------------------------------------------------------

#[test]
fn a_wake_burst_runs_ahead_of_the_usual_backoff() {
    let mut manager = PowerManager::central(0);
    let commands = manager.burst_advertising(0, &NO_SLEEP);
    assert_eq!(
        commands.as_slice(),
        [
            SetSplitTxPower(-4),
            SetHostTxPower(0),
            SetScanDuty(ScanMode::Fast),
            SetAdvDuty(AdvMode::Burst),
            SampleBattery,
        ],
        "the startup commands, with the burst in place of Fast"
    );
    let _ = manager.on_split_connected(true, 0, &NO_SLEEP);

    let log = run_until(&mut manager, &NO_SLEEP, 0, HOUR_MS);
    let fast_ms = ADV_BURST_WINDOW_MS;
    let slow_ms = fast_ms + ADV_FAST_WINDOW_MS;
    assert_eq!(
        adv_changes(&log),
        [
            (fast_ms, AdvMode::Fast),
            (slow_ms, AdvMode::Slow),
            (slow_ms + ADV_SLOW_WINDOW_MS, AdvMode::Stopped),
        ]
    );
}

#[test]
fn activity_neither_extends_nor_repeats_a_burst() {
    let mut manager = hostless_central();
    assert_eq!(
        manager.burst_advertising(1_000, &NO_SLEEP).as_slice(),
        [SetAdvDuty(AdvMode::Burst)]
    );

    // Typing all through the burst leaves its end where it was.
    for at in (1_500..1_000 + ADV_BURST_WINDOW_MS).step_by(500) {
        let commands = manager.on_activity(at, &NO_SLEEP);
        assert!(!commands.iter().any(|c| matches!(c, SetAdvDuty(_))));
    }
    let end_ms = 1_000 + ADV_BURST_WINDOW_MS;
    let log = run_until(&mut manager, &NO_SLEEP, 5_500, end_ms);
    assert_eq!(adv_changes(&log), [(end_ms, AdvMode::Fast)]);

    // Neither does typing after it, once the backoff slowed down, nor a
    // host that connects and drops: those re-arm Fast only.
    let log = run_until(&mut manager, &NO_SLEEP, end_ms, HOUR_MS);
    assert_eq!(
        adv_changes(&log).last(),
        Some(&(
            end_ms + ADV_FAST_WINDOW_MS + ADV_SLOW_WINDOW_MS,
            AdvMode::Stopped
        ))
    );
    let commands = manager.on_activity(HOUR_MS, &NO_SLEEP);
    assert_eq!(
        commands.as_slice(),
        [SetAdvDuty(AdvMode::Fast), SetSplitSubrate(1)]
    );
    let _ = manager.on_host_connected(false, true, HOUR_MS + 1, &NO_SLEEP);
    let commands = manager.on_host_connected(false, false, HOUR_MS + 2, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
}

#[test]
fn a_host_that_connects_ends_the_burst_for_good() {
    let mut manager = hostless_central();
    let _ = manager.burst_advertising(0, &NO_SLEEP);
    let commands = manager.on_host_connected(false, true, 800, &NO_SLEEP);
    assert!(commands.contains(&SetAdvDuty(AdvMode::Stopped)));
    let commands = manager.on_host_connected(false, false, 1_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
    let log = run_until(&mut manager, &NO_SLEEP, 1_000, 40_000);
    assert_eq!(
        adv_changes(&log),
        [(1_000 + ADV_FAST_WINDOW_MS, AdvMode::Slow)],
        "the old burst deadline is gone"
    );
}

#[test]
fn a_profile_switch_burst_lifts_the_suppression() {
    let mut manager = hostless_central();
    let _ = manager.set_adv_suppressed(true, 1_000, &NO_SLEEP);

    let commands = manager.burst_advertising(2_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Burst)]);
    assert!(!manager.adv_suppressed());

    // A second switch during the burst starts a full one for the new
    // profile; nothing to command, the radio already bursts.
    assert!(manager.burst_advertising(4_000, &NO_SLEEP).is_empty());
    let log = run_until(&mut manager, &NO_SLEEP, 4_000, 20_000);
    assert_eq!(
        adv_changes(&log),
        [(4_000 + ADV_BURST_WINDOW_MS, AdvMode::Fast)]
    );
}

#[test]
fn suppressing_stops_a_burst() {
    let mut manager = hostless_central();
    let _ = manager.burst_advertising(0, &NO_SLEEP);
    let commands = manager.set_adv_suppressed(true, 1_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Stopped)]);
    assert!(manager.on_activity(2_000, &NO_SLEEP).is_empty());
    // Lifting the suppression on its own re-arms Fast, not the burst.
    let commands = manager.set_adv_suppressed(false, 3_000, &NO_SLEEP);
    assert_eq!(commands.as_slice(), [SetAdvDuty(AdvMode::Fast)]);
}

#[test]
fn no_burst_while_a_host_is_connected_or_asleep() {
    let mut manager = linked_central();
    let _ = manager.set_adv_suppressed(true, 500, &POLICY);
    assert!(manager.burst_advertising(1_000, &POLICY).is_empty());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
    assert!(!manager.adv_suppressed(), "the suppression is still lifted");

    let mut manager = hostless_central();
    let _ = manager.request_sleep_now(1_000);
    assert!(manager.is_sleeping());
    assert!(manager.burst_advertising(1_500, &NO_SLEEP).is_empty());
    assert_eq!(manager.adv_mode(), AdvMode::Stopped);
}

#[test]
fn a_peripheral_bursts_until_the_central_finds_it() {
    let mut manager = PowerManager::peripheral(0);
    let commands = manager.burst_advertising(0, &POLICY);
    assert_eq!(
        commands.as_slice(),
        [
            SetSplitTxPower(-4),
            SetAdvDuty(AdvMode::Burst),
            SampleBattery
        ]
    );
    let commands = manager.on_split_connected(true, 300, &POLICY);
    assert!(commands.contains(&SetAdvDuty(AdvMode::Stopped)));
    // A lost link searches from Fast, as it always did.
    let commands = manager.on_split_connected(false, 60_000, &POLICY);
    assert!(commands.contains(&SetAdvDuty(AdvMode::Fast)));
    assert!(!commands.contains(&SetAdvDuty(AdvMode::Burst)));
}

#[test]
fn a_peripheral_does_not_sleep_on_its_timer_during_a_burst() {
    let policy = PowerPolicy {
        sleep_timeout_ms: 1_000,
        ..POLICY
    };
    let mut manager = PowerManager::peripheral(0);
    let _ = manager.burst_advertising(0, &policy);
    let log = run_until(&mut manager, &policy, 0, ADV_BURST_WINDOW_MS);
    assert!(!log.iter().any(|&(_, c)| c == EnterSystemOff));
    assert_eq!(manager.adv_mode(), AdvMode::Fast);
}
