//! Runs every screen in the registry through every fixture. A new design is
//! covered as soon as it is listed in `SCREENS`.
#![cfg(feature = "fixtures")]

use wren_ui::{
    Command, HEIGHT, Half, HostLink, Model, Rect, SCREENS, Target, Ui, View, WIDTH,
    fixtures::{Rig, STATES, typical},
};

/// The smallest side a finger hits reliably on this panel: about 7 mm.
const FINGER: i16 = 56;

fn each(mut f: impl FnMut(&str, Rig)) {
    for (i, screen) in SCREENS.iter().enumerate() {
        for (state, make) in STATES {
            f(&format!("{} / {state}", screen.name()), make(i as u8));
        }
    }
}

fn screens(mut f: impl FnMut(&str, u8)) {
    for (i, screen) in SCREENS.iter().enumerate() {
        f(screen.name(), i as u8);
    }
}

fn find(rig: &Rig, want: impl Fn(&Target) -> bool) -> Option<Rect> {
    rig.ui
        .scene()
        .targets()
        .iter()
        .find(|(_, t)| want(t))
        .map(|(r, _)| *r)
}

fn target(rig: &Rig, want: impl Fn(&Target) -> bool) -> Rect {
    find(rig, want).expect("target missing")
}

#[test]
fn scenes_fit_their_lists() {
    each(|name, rig| {
        assert!(
            !rig.ui.scene().overflowed(),
            "{name}: too many items, targets or letters"
        );
    });
}

#[test]
fn touch_targets_are_finger_sized_and_on_the_panel() {
    each(|name, rig| {
        assert!(
            !rig.ui.scene().targets().is_empty(),
            "{name}: nothing to touch"
        );
        for (r, t) in rig.ui.scene().targets() {
            assert!(
                r.w >= FINGER && r.h >= FINGER,
                "{name}: {t:?} is {}x{}",
                r.w,
                r.h
            );
            assert_eq!(*r, r.clip(Rect::FULL), "{name}: {t:?} leaves the panel");
        }
    });
}

#[test]
fn text_stays_on_the_panel_and_apart() {
    each(|name, rig| {
        if name.contains("swipe-") {
            return; // Things slide past each other on purpose.
        }
        let texts: Vec<_> = rig.ui.scene().texts().collect();
        for (i, (r, t)) in texts.iter().enumerate() {
            assert_eq!(*r, r.clip(Rect::FULL), "{name}: {t:?} leaves the panel");
            for (x, y) in [
                (r.x, r.y),
                (r.right(), r.y),
                (r.x, r.bottom()),
                (r.right(), r.bottom()),
            ] {
                assert!(!in_corner(x, y), "{name}: {t:?} is cut by a rounded corner");
            }
            for (o, u) in &texts[i + 1..] {
                assert!(r.clip(*o).is_empty(), "{name}: {t:?} touches {u:?}");
            }
        }
    });
}

fn in_corner(x: i16, y: i16) -> bool {
    let c = wren_ui::CORNER;
    let (dx, dy) = ((c - x).max(x - (WIDTH - c)), (c - y).max(y - (HEIGHT - c)));
    dx > 0 && dy > 0 && i32::from(dx).pow(2) + i32::from(dy).pow(2) > i32::from(c).pow(2)
}

/// Painting only what changed has to look the same as painting everything.
#[test]
fn partial_and_full_repaints_agree() {
    each(|name, mut rig| {
        let partial = rig.panel.clone();
        rig.ui.invalidate();
        rig.settle();
        assert!(rig.panel == partial, "{name}: stale pixels");
    });
}

/// Wakes and repainted pixels allowed in a minute at rest.
const REST: (usize, usize) = (90, 400_000);
/// The same while pairing, which ends within a minute and has someone
/// watching.
const PAIRING: (usize, usize) = (150, 1_000_000);

#[test]
fn every_state_rests() {
    each(|name, mut rig| {
        let model = rig.ui.model();
        let pairing = model.hosts.iter().any(|h| h.link == HostLink::Pairing);
        let (most_wakes, most_pixels) = if pairing { PAIRING } else { REST };
        rig.take_painted();
        let wakes = rig.run(60_000);
        let pixels = rig.take_painted();
        assert!(
            wakes <= most_wakes && pixels < most_pixels,
            "{name}: woke {wakes} times and painted {pixels} px in a quiet minute"
        );
    });
}

#[test]
fn a_dark_screen_does_nothing_and_a_touch_only_wakes_it() {
    screens(|name, i| {
        let mut rig = Rig::new(i, &typical());
        rig.run(11 * 60_000);
        assert_eq!(rig.ui.backlight(rig.now), 0);
        assert_eq!(rig.run(600_000), 0, "{name}: woke in the dark");
        rig.tap(WIDTH / 2, HEIGHT / 2);
        assert!(rig.ui.backlight(rig.now) > 0);
        assert_eq!(rig.ui.next_command(), Some(Command::Wake));
        assert_eq!(rig.ui.next_command(), None);
        assert_eq!(rig.ui.view(), View::Home);
        // Only a touch on a dark screen wakes anything.
        rig.tap(WIDTH / 2, HEIGHT / 2);
        while let Some(command) = rig.ui.next_command() {
            assert_ne!(command, Command::Wake, "{name}: woke a lit screen");
        }
    });
}

#[test]
fn cancelling_a_contact_does_not_commit_it_or_leave_a_hold_pending() {
    screens(|_, i| {
        let mut rig = Rig::new(i, &typical());
        let hosts = target(&rig, |t| *t == Target::Hosts);
        rig.press(hosts.x + hosts.w / 2, hosts.y + hosts.h / 2);
        rig.ui.cancel_touch();
        rig.run(1_000);
        rig.lift();
        assert_eq!(rig.ui.view(), View::Home);
        assert_eq!(rig.ui.next_command(), None);
        rig.drag(-90, 0);
        rig.ui.cancel_touch();
        rig.lift();
        assert_eq!(rig.ui.next_command(), None);
    });
}

#[test]
fn swiping_sideways_changes_the_computer() {
    screens(|_, i| {
        let mut rig = Rig::new(i, &typical());
        rig.swipe(-90, 0);
        assert_eq!(rig.ui.next_command(), Some(Command::SelectHost(1)));
        rig.swipe(90, 0);
        assert_eq!(
            rig.ui.next_command(),
            Some(Command::SelectHost(3)),
            "skips the empty place"
        );
        rig.swipe(-30, 0);
        assert_eq!(rig.ui.next_command(), None, "too short");
    });
}

#[test]
fn every_computer_can_be_reached_in_the_switcher() {
    screens(|name, i| {
        for h in 0..5u8 {
            let mut m = typical();
            m.host = if h == 2 { 0 } else { 2 };
            let mut rig = Rig::new(i, &m);
            let hosts = target(&rig, |t| *t == Target::Hosts);
            rig.tap_in(hosts);
            assert_eq!(rig.ui.view(), View::Switcher);
            for _ in 0..SCREENS[usize::from(i)].switcher_pages() {
                if find(&rig, |t| *t == Target::Host(h)).is_some() {
                    break;
                }
                rig.swipe(-90, 0);
            }
            let row = target(&rig, |t| *t == Target::Host(h));
            rig.tap_in(row);
            let want = if h == 4 {
                Command::Pair(4)
            } else {
                Command::SelectHost(h)
            };
            assert_eq!(rig.ui.next_command(), Some(want), "{name}");
        }
    });
}

/// The switcher on its first page with place 1 waiting for a new computer.
fn pairing_on_place_one(screen: u8) -> Rig {
    let mut m = typical();
    m.host = 1;
    m.hosts[1].link = HostLink::Pairing;
    let mut rig = Rig::new(screen, &m);
    let hosts = target(&rig, |t| *t == Target::Hosts);
    rig.tap_in(hosts);
    assert_eq!(rig.ui.view(), View::Switcher);
    rig
}

#[test]
fn choosing_another_computer_while_pairing_only_stops_it() {
    screens(|name, i| {
        let mut rig = pairing_on_place_one(i);
        let usb = target(&rig, |t| *t == Target::Host(0));
        rig.tap_in(usb);
        assert_eq!(
            rig.ui.next_command(),
            Some(Command::SelectHost(0)),
            "{name}"
        );
        assert_eq!(rig.ui.next_command(), Some(Command::StopPairing), "{name}");
        assert_eq!(rig.ui.next_command(), None, "{name}");
    });
}

#[test]
fn tapping_the_place_that_is_pairing_stops_it() {
    screens(|name, i| {
        let mut rig = pairing_on_place_one(i);
        let place = target(&rig, |t| *t == Target::Host(1));
        rig.tap_in(place);
        assert_eq!(rig.ui.next_command(), Some(Command::StopPairing), "{name}");
        assert_eq!(rig.ui.view(), View::Switcher, "{name}");
    });
}

fn commands(rig: &mut Rig) -> Vec<Command> {
    std::iter::from_fn(|| rig.ui.next_command()).collect()
}

/// Closing the list may only stop a pairing, never start one or switch,
/// whatever the model still shows.
#[test]
fn closing_the_list_never_pairs_or_switches() {
    screens(|name, i| {
        let mut m = typical();
        m.host = 4;
        m.hosts[4].link = HostLink::Pairing;

        // Tap a ready computer while another place pairs.
        let mut rig = Rig::new(i, &m);
        let place = switcher_at(&mut rig, i, 1);
        rig.tap_in(place);
        assert_eq!(rig.ui.view(), View::Home, "{name}");
        assert_eq!(
            commands(&mut rig),
            [Command::SelectHost(1), Command::StopPairing],
            "{name}: tap a ready computer"
        );

        // Close while pairing, or with a stale model whose window already
        // ended in the firmware: the UI cannot tell, and only a stop goes
        // out, which does nothing there.
        let mut rig = Rig::new(i, &m);
        switcher_at(&mut rig, i, 4);
        rig.swipe(0, 90);
        assert_eq!(rig.ui.view(), View::Home, "{name}");
        assert_eq!(
            commands(&mut rig),
            [Command::StopPairing],
            "{name}: close while pairing"
        );

        // Once the model shows the place empty again, closing sends nothing.
        m.hosts[4].link = HostLink::Empty;
        let mut rig = Rig::new(i, &m);
        switcher_at(&mut rig, i, 4);
        rig.swipe(0, 90);
        assert_eq!(rig.ui.view(), View::Home, "{name}");
        assert_eq!(commands(&mut rig), [], "{name}: close after pairing");
    });
}

/// Opens the switcher and turns to the page that shows computer `h`.
fn switcher_at(rig: &mut Rig, screen: u8, h: u8) -> Rect {
    let hosts = target(rig, |t| *t == Target::Hosts);
    rig.tap_in(hosts);
    for _ in 0..SCREENS[usize::from(screen)].switcher_pages() {
        if let Some(r) = find(rig, |t| *t == Target::Host(h)) {
            return r;
        }
        rig.swipe(-90, 0);
    }
    target(rig, |t| *t == Target::Host(h))
}

fn hold_in(rig: &mut Rig, r: Rect) {
    rig.press(r.x + r.w / 2, r.y + r.h / 2);
    rig.run(1_000);
}

#[test]
fn holding_a_computer_in_the_list_pairs_a_new_one_in_its_place() {
    screens(|name, i| {
        let mut m = typical();
        let mut rig = Rig::new(i, &m);
        let place = switcher_at(&mut rig, i, 2);
        hold_in(&mut rig, place);
        assert_eq!(rig.ui.next_command(), Some(Command::Pair(2)), "{name}");
        rig.lift();
        assert_eq!(rig.ui.next_command(), None, "{name}: no tap after a hold");
        m.hosts[2].link = HostLink::Pairing;
        rig.set(&m);
        rig.run(20_000);
        assert_eq!(rig.ui.view(), View::Switcher, "{name}");
        // Tapping it again keeps the old computer.
        let place = target(&rig, |t| *t == Target::Host(2));
        rig.tap_in(place);
        assert_eq!(rig.ui.next_command(), Some(Command::StopPairing), "{name}");
        // So does leaving the list.
        rig.swipe(0, 90);
        assert_eq!(rig.ui.view(), View::Home, "{name}");
        assert_eq!(rig.ui.next_command(), Some(Command::StopPairing), "{name}");
    });
}

#[test]
fn holding_usb_does_not_pair_and_a_tap_still_switches() {
    screens(|name, i| {
        let mut m = typical();
        m.host = 1;
        let mut rig = Rig::new(i, &m);
        let usb = switcher_at(&mut rig, i, 0);
        hold_in(&mut rig, usb);
        assert_eq!(rig.ui.next_command(), None, "{name}");
        rig.lift();
        let mut rig = Rig::new(i, &m);
        let place = switcher_at(&mut rig, i, 2);
        rig.tap_in(place);
        assert_eq!(
            rig.ui.next_command(),
            Some(Command::SelectHost(2)),
            "{name}"
        );
    });
}

#[test]
fn the_switcher_closes_by_itself_but_not_while_pairing() {
    screens(|_, i| {
        let mut rig = Rig::new(i, &typical());
        rig.swipe(0, -90);
        rig.run(8_000);
        assert_eq!(rig.ui.view(), View::Switcher);
        let mut m = typical();
        m.hosts[4].link = HostLink::Pairing;
        rig.set(&m);
        rig.run(40_000);
        assert_eq!(rig.ui.view(), View::Switcher);
        m.hosts[4].link = HostLink::Ready;
        rig.set(&m);
        rig.run(10_000);
        assert_eq!(rig.ui.view(), View::Home);
        assert_eq!(rig.ui.next_command(), None);
    });
}

#[test]
fn layers_lock_by_touch_and_hold_returns_to_base() {
    screens(|name, i| {
        let mut rig = Rig::new(i, &typical());
        let nav = |t: &Target| matches!(t, Target::Layer | Target::Lock(1));
        let area = target(&rig, nav);
        rig.tap_in(area);
        assert_eq!(rig.ui.next_command(), Some(Command::LockLayer(1)), "{name}");
        let mut m = typical();
        (m.layer, m.locked) = (1, 1);
        rig.set(&m);
        rig.run(1_000);
        let area = target(&rig, nav);
        rig.press(area.x + area.w / 2, area.y + area.h / 2);
        rig.run(600);
        assert_eq!(rig.ui.next_command(), Some(Command::LockLayer(0)));
        rig.lift();
        assert_eq!(
            rig.ui.next_command(),
            None,
            "letting go of a hold is not a tap"
        );
    });
}

#[test]
fn holding_the_computer_changes_the_design() {
    let n = SCREENS.len() as u8;
    let mut rig = Rig::new(0, &typical());
    for want in (0..n).map(|i| (i + 1) % n) {
        let area = target(&rig, |t| *t == Target::Hosts);
        rig.press(area.x + area.w / 2, area.y + area.h / 2);
        rig.run(1_000);
        rig.lift();
        assert_eq!(rig.ui.next_command(), Some(Command::SaveScreen(want)));
        assert_eq!(rig.ui.screen(), want);
        assert_eq!(rig.ui.view(), View::Home);
    }
}

#[test]
fn a_short_dropout_is_no_warning_and_a_new_one_warns_again() {
    screens(|name, i| {
        let alert = |r: &Rig| find(r, |t| *t == Target::Alert);
        let mut rig = Rig::new(i, &typical());
        let mut lost = typical();
        lost.halves[1] = Half::Lost;
        rig.set(&lost);
        rig.run(2_000);
        assert_eq!(alert(&rig), None);
        rig.run(3_000);
        let area = alert(&rig).unwrap_or_else(|| panic!("{name}: no warning"));
        rig.tap_in(area);
        assert_eq!(alert(&rig), None, "{name}: tapping dismisses it");
        rig.set(&typical());
        rig.set(&lost);
        rig.run(5_000);
        assert!(alert(&rig).is_some());
    });
}

#[test]
fn one_tap_dismisses_a_warning_about_both_halves() {
    screens(|name, i| {
        let mut m = typical();
        m.halves = [Half::Lost; 2];
        let mut rig = Rig::new(i, &m);
        let area = target(&rig, |t| *t == Target::Alert);
        rig.tap_in(area);
        assert_eq!(find(&rig, |t| *t == Target::Alert), None, "{name}");
    });
}

#[test]
fn an_unknown_design_falls_back() {
    let mut ui = Ui::new();
    ui.set_screen(200);
    ui.set_model(&Model::default(), 1);
    ui.refresh(1);
    assert_eq!(ui.screen(), 0);
}

fn go_dark(name: &str, rig: &mut Rig) {
    rig.run(11 * 60_000);
    assert_eq!(rig.ui.backlight(rig.now), 0, "{name}: still lit");
}

#[test]
fn a_dismissed_low_battery_stays_dismissed_until_it_recovers() {
    screens(|name, i| {
        let alert = |r: &Rig| find(r, |t| *t == Target::Alert);
        let mut m = typical();
        m.halves[0] = Half::Linked(Some(15));
        let mut rig = Rig::new(i, &m);
        let area = alert(&rig).unwrap_or_else(|| panic!("{name}: no warning"));
        rig.tap_in(area);
        go_dark(name, &mut rig);
        for half in [
            Half::Linked(Some(16)),
            Half::Linked(Some(15)),
            Half::Asleep,
            Half::Linked(None),
            Half::Linked(Some(14)),
        ] {
            m.halves[0] = half;
            rig.set(&m);
            rig.run(5_000);
            assert_eq!(
                rig.ui.backlight(rig.now),
                0,
                "{name}: {half:?} lit the screen"
            );
        }
        m.halves[0] = Half::Linked(Some(60));
        rig.set(&m);
        m.halves[0] = Half::Linked(Some(15));
        rig.set(&m);
        assert!(
            rig.ui.backlight(rig.now) > 0,
            "{name}: a new low did not wake it"
        );
        assert!(alert(&rig).is_some(), "{name}: a new low did not warn");
    });
}

#[test]
fn a_low_battery_warning_does_not_flicker_at_the_threshold() {
    screens(|name, i| {
        let alert = |r: &Rig| find(r, |t| *t == Target::Alert);
        let mut m = typical();
        m.halves[1] = Half::Linked(Some(15));
        let mut rig = Rig::new(i, &m);
        for p in [16, 15, 16, 20] {
            m.halves[1] = Half::Linked(Some(p));
            rig.set(&m);
            assert!(alert(&rig).is_some(), "{name}: gone at {p}%");
        }
        m.halves[1] = Half::Linked(Some(30));
        rig.set(&m);
        assert_eq!(alert(&rig), None, "{name}: still there after charging");
    });
}

#[test]
fn a_dark_screen_lights_only_for_a_warning_it_shows() {
    screens(|name, i| {
        let mut rig = Rig::new(i, &typical());
        go_dark(name, &mut rig);
        let mut lost = typical();
        lost.halves[1] = Half::Lost;
        rig.set(&lost);
        rig.run(1_000);
        rig.set(&typical());
        rig.run(10_000);
        assert_eq!(rig.ui.backlight(rig.now), 0, "{name}: a dropout lit it");
        rig.set(&lost);
        rig.run(3_000);
        assert_eq!(
            rig.ui.backlight(rig.now),
            0,
            "{name}: lit before the warning"
        );
        rig.run(2_000);
        assert!(
            rig.ui.backlight(rig.now) > 0,
            "{name}: the warning stayed dark"
        );
        assert!(find(&rig, |t| *t == Target::Alert).is_some(), "{name}");
    });
}

#[test]
fn a_dismissed_lost_half_stays_dismissed_until_it_links() {
    screens(|name, i| {
        let alert = |r: &Rig| find(r, |t| *t == Target::Alert);
        let mut m = typical();
        m.halves[0] = Half::Lost;
        let mut rig = Rig::new(i, &m);
        let area = alert(&rig).unwrap_or_else(|| panic!("{name}: no warning"));
        rig.tap_in(area);
        for half in [Half::Searching, Half::Asleep, Half::Lost] {
            m.halves[0] = half;
            rig.set(&m);
            rig.run(5_000);
            assert_eq!(alert(&rig), None, "{name}: back after {half:?}");
        }
    });
}

#[test]
fn the_layer_in_use_shows_even_above_the_layers_with_keys() {
    screens(|name, i| {
        let mut m = typical();
        m.layer = 6;
        m.layer_names[6] = "Fn".try_into().unwrap_or_default();
        let rig = Rig::new(i, &m);
        assert!(
            rig.ui.scene().texts().any(|(_, t)| t == "Fn"),
            "{name}: shows another layer"
        );
    });
}

#[test]
fn choosing_the_same_design_keeps_the_switcher_page() {
    screens(|name, i| {
        let mut rig = Rig::new(i, &typical());
        rig.swipe(0, -90);
        rig.swipe(-90, 0);
        let before = rig.panel.clone();
        rig.ui.set_screen(i);
        rig.settle();
        assert!(rig.panel == before, "{name}: the page changed");
    });
}

#[test]
fn a_computer_waiting_to_pair_looks_different_from_a_free_place() {
    screens(|name, i| {
        let mut rig = Rig::new(i, &typical());
        rig.swipe(0, -90);
        for _ in 0..SCREENS[usize::from(i)].switcher_pages() {
            if find(&rig, |t| *t == Target::Host(4)).is_some() {
                break;
            }
            rig.swipe(-90, 0);
        }
        let area = target(&rig, |t| *t == Target::Host(4));
        let pixels = |r: &Rig| {
            (area.y..area.bottom())
                .flat_map(|y| {
                    let at = y as usize * WIDTH as usize + area.x as usize;
                    r.panel[at..at + area.w as usize].to_vec()
                })
                .collect::<Vec<_>>()
        };
        let free = pixels(&rig);
        let mut m = typical();
        m.hosts[4].link = HostLink::Pairing;
        rig.set(&m);
        assert!(pixels(&rig) != free, "{name}: pairing looks free");
    });
}

fn press_in(rig: &mut Rig, r: Rect) {
    rig.press(r.x + r.w / 2, r.y + r.h / 2);
}

/// Opens the list at the place that is pairing, ready to touch it.
fn pairing_at_place_four(screen: u8) -> (Rig, Model, Rect) {
    let mut m = typical();
    m.hosts[4].link = HostLink::Pairing;
    let mut rig = Rig::new(screen, &m);
    let place = switcher_at(&mut rig, screen, 4);
    commands(&mut rig);
    (rig, m, place)
}

#[test]
fn a_cancel_that_lands_as_pairing_times_out_does_not_pair_again() {
    screens(|name, i| {
        // The firmware hands over the model, then the touch queued before it.
        let (mut rig, mut m, place) = pairing_at_place_four(i);
        m.hosts[4].link = HostLink::Empty;
        rig.ui.set_model(&m, rig.now);
        rig.tap_in(place);
        assert_eq!(
            commands(&mut rig),
            [Command::StopPairing],
            "{name}: the window ended before the touch arrived"
        );

        let (mut rig, mut m, place) = pairing_at_place_four(i);
        press_in(&mut rig, place);
        m.hosts[4].link = HostLink::Empty;
        rig.set(&m);
        rig.run(60);
        rig.lift();
        assert_eq!(
            commands(&mut rig),
            [Command::StopPairing],
            "{name}: the window ended under the finger"
        );
    });
}

#[test]
fn a_cancel_that_lands_as_pairing_succeeds_does_not_replace_or_switch() {
    screens(|name, i| {
        for held in [60, 1_000] {
            let (mut rig, mut m, place) = pairing_at_place_four(i);
            press_in(&mut rig, place);
            m.hosts[4].link = HostLink::Ready;
            rig.set(&m);
            rig.run(held);
            rig.lift();
            let sent = commands(&mut rig);
            assert!(
                sent.iter().all(|c| *c == Command::StopPairing),
                "{name}: held {held} ms and sent {sent:?}"
            );
        }
    });
}

#[test]
fn closing_the_list_stops_a_pairing_the_model_does_not_show_yet() {
    screens(|name, i| {
        let mut rig = Rig::new(i, &typical());
        let place = switcher_at(&mut rig, i, 4);
        rig.tap_in(place);
        assert_eq!(commands(&mut rig), [Command::Pair(4)], "{name}");
        rig.swipe(0, 90);
        assert_eq!(rig.ui.view(), View::Home, "{name}");
        assert_eq!(commands(&mut rig), [Command::StopPairing], "{name}");
    });
}

fn nav(t: &Target) -> bool {
    matches!(t, Target::Layer | Target::Lock(1))
}

/// Puts a finger on what `at` finds, applies `change` to the model, and
/// lets go after `ms`. Returns what was sent from the finger down on.
fn touch_while(
    rig: &mut Rig,
    m: &mut Model,
    at: impl Fn(&Rig) -> Rect,
    change: impl Fn(&mut Model),
    ms: u64,
) -> Vec<Command> {
    let r = at(rig);
    commands(rig);
    press_in(rig, r);
    change(m);
    rig.set(m);
    rig.run(ms);
    rig.lift();
    commands(rig)
}

#[test]
fn a_tap_whose_meaning_changes_under_the_finger_does_nothing() {
    screens(|name, i| {
        let host = |h: u8| move |r: &Rig| target(r, |t| *t == Target::Host(h));
        for (what, h, link) in [
            ("a free place paired elsewhere", 4, HostLink::Ready),
            ("a computer forgotten", 2, HostLink::Empty),
        ] {
            let change = |m: &mut Model| m.hosts[usize::from(h)].link = link;
            let mut m = typical();
            let mut rig = Rig::new(i, &m);
            switcher_at(&mut rig, i, h);
            let sent = touch_while(&mut rig, &mut m, host(h), change, 60);
            assert_eq!(sent, [], "{name}: {what}");
        }

        let mut m = typical();
        let mut rig = Rig::new(i, &m);
        let at = |r: &Rig| target(r, nav);
        let sent = touch_while(&mut rig, &mut m, at, |m| (m.layer, m.locked) = (1, 1), 60);
        assert_eq!(sent, [], "{name}: the layer locked meanwhile");

        let mut m = typical();
        m.halves[0] = Half::Linked(Some(15));
        let mut rig = Rig::new(i, &m);
        let at = |r: &Rig| target(r, |t| *t == Target::Alert);
        let change = |m: &mut Model| m.halves = [Half::Linked(Some(80)), Half::Linked(Some(10))];
        touch_while(&mut rig, &mut m, at, change, 60);
        assert!(
            find(&rig, |t| *t == Target::Alert).is_some(),
            "{name}: dismissed a warning that replaced the one touched"
        );

        let mut m = typical();
        let mut rig = Rig::new(i, &m);
        rig.drag(-90, 0);
        m.host = 1;
        rig.set(&m);
        rig.lift();
        assert_eq!(
            commands(&mut rig),
            [],
            "{name}: the computer changed mid-swipe"
        );
    });
}

#[test]
fn a_hold_whose_meaning_changes_before_it_is_due_does_nothing() {
    screens(|name, i| {
        let mut m = typical();
        let mut rig = Rig::new(i, &m);
        switcher_at(&mut rig, i, 2);
        let at = |r: &Rig| target(r, |t| *t == Target::Host(2));
        let forget = |m: &mut Model| m.hosts[2].link = HostLink::Empty;
        let sent = touch_while(&mut rig, &mut m, at, forget, 1_000);
        assert_eq!(
            sent,
            [],
            "{name}: the computer was forgotten under the finger"
        );
    });
}

/// What typing does to the model all the time.
fn type_a_key(m: &mut Model) {
    m.keys ^= 1 << 7;
    if let Half::Linked(Some(p)) = &mut m.halves[0] {
        *p -= 1;
    }
}

#[test]
fn touches_still_work_while_typing_changes_the_model() {
    screens(|name, i| {
        let mut m = typical();
        let mut rig = Rig::new(i, &m);
        let sent = touch_while(&mut rig, &mut m, |r| target(r, nav), type_a_key, 60);
        assert_eq!(sent, [Command::LockLayer(1)], "{name}: tap a layer");

        let host = |r: &Rig| target(r, |t| *t == Target::Host(2));
        let mut m = typical();
        let mut rig = Rig::new(i, &m);
        switcher_at(&mut rig, i, 2);
        let sent = touch_while(&mut rig, &mut m, host, type_a_key, 60);
        assert_eq!(sent, [Command::SelectHost(2)], "{name}: tap a computer");
        assert_eq!(rig.ui.view(), View::Home, "{name}");

        let mut m = typical();
        let mut rig = Rig::new(i, &m);
        switcher_at(&mut rig, i, 2);
        let sent = touch_while(&mut rig, &mut m, host, type_a_key, 1_000);
        assert_eq!(sent, [Command::Pair(2)], "{name}: hold a computer");

        let mut m = typical();
        m.halves[0] = Half::Linked(Some(15));
        let mut rig = Rig::new(i, &m);
        let alert = |r: &Rig| target(r, |t| *t == Target::Alert);
        touch_while(&mut rig, &mut m, alert, type_a_key, 60);
        assert_eq!(find(&rig, |t| *t == Target::Alert), None, "{name}: dismiss");

        let mut m = typical();
        let mut rig = Rig::new(i, &m);
        rig.drag(-90, 0);
        type_a_key(&mut m);
        rig.set(&m);
        rig.lift();
        assert_eq!(
            commands(&mut rig),
            [Command::SelectHost(1)],
            "{name}: swipe"
        );
    });
}

#[test]
fn a_screen_woken_only_when_it_asks_misses_nothing_while_typing() {
    screens(|name, i| {
        let mut m = typical();
        let (mut lazy, mut eager) = (Rig::new(i, &m), Rig::new(i, &m));
        let mut next = lazy.settle();
        for step in 0..1_800u64 {
            lazy.now += 5;
            eager.now += 5;
            // Typing fast enough to move the speed, though between keys
            // only the ageing of old ones can change it.
            if step < 1_400 && step % 30 == 0 {
                type_a_key(&mut m);
                lazy.set(&m);
                eager.set(&m);
                next = lazy.settle();
            } else if next.is_some_and(|t| t <= lazy.now) {
                next = lazy.settle();
            }
            eager.settle();
            assert!(lazy.panel == eager.panel, "{name}: {} ms", step * 5);
        }
    });
}

#[test]
fn a_touch_asks_to_look_for_a_missing_half_once() {
    screens(|name, i| {
        for half in [Half::Lost, Half::Searching] {
            let mut m = typical();
            m.halves[1] = half;
            let mut rig = Rig::new(i, &m);
            commands(&mut rig);
            rig.drag(0, 90);
            rig.lift();
            let wakes = commands(&mut rig);
            let wakes = wakes.iter().filter(|c| **c == Command::Wake).count();
            assert_eq!(wakes, 1, "{name}: {half:?}");
        }
    });
}

#[test]
fn a_swipe_that_wakes_the_screen_never_switches() {
    screens(|name, i| {
        // The queue overflows partway, and the rest of the swipe arrives as
        // a new contact on a screen that is lit by now.
        let mut rig = Rig::new(i, &typical());
        go_dark(name, &mut rig);
        let (x, y) = (WIDTH / 2 + 45, HEIGHT / 2);
        for step in 0..=8 {
            if step == 3 {
                rig.ui.cancel_touch();
            }
            rig.press(x - 90 * step / 8, y);
            rig.run(12);
        }
        rig.lift();
        assert_eq!(commands(&mut rig), [Command::Wake], "{name}: with a cancel");
        rig.swipe(-90, 0);
        assert_eq!(
            commands(&mut rig),
            [Command::SelectHost(1)],
            "{name}: the next swipe"
        );

        // A key press reaches the screen just before the older touch.
        let mut m = typical();
        let mut rig = Rig::new(i, &m);
        go_dark(name, &mut rig);
        type_a_key(&mut m);
        rig.ui.set_model(&m, rig.now);
        rig.swipe(-90, 0);
        assert_eq!(commands(&mut rig), [Command::Wake], "{name}: after a key");
    });
}

/// How long the panel takes to wake and paint before its light comes on.
const LIGHT_MS: u64 = 200;

/// Wakes a dark screen with a key as the firmware does: the frame is drawn
/// at once and the light comes on `LIGHT_MS` later. Touch reports that
/// queue meanwhile keep their own, earlier times. Returns when it lit.
fn wake_with_a_key(name: &str, rig: &mut Rig, m: &mut Model) -> u64 {
    go_dark(name, rig);
    type_a_key(m);
    rig.ui.set_model(m, rig.now);
    rig.ui.refresh(rig.now);
    assert_ne!(
        rig.ui.backlight(rig.now),
        0,
        "{name}: a key did not wake it"
    );
    rig.ui.light_on(rig.now + LIGHT_MS);
    rig.now + LIGHT_MS
}

#[test]
fn a_touch_that_lands_before_the_light_comes_on_only_wakes() {
    screens(|name, i| {
        for gesture in ["swipe", "tap", "hold the layer", "hold the computer"] {
            let mut m = typical();
            let mut rig = Rig::new(i, &m);
            let on = wake_with_a_key(name, &mut rig, &mut m);
            rig.now = on - 50;
            let layer = target(&rig, nav);
            let computer = target(&rig, |t| *t == Target::Hosts);
            match gesture {
                "swipe" => rig.swipe(-90, 0),
                "tap" => rig.tap_in(layer),
                "hold the layer" => hold_in(&mut rig, layer),
                _ => hold_in(&mut rig, computer),
            }
            rig.lift();
            assert!(rig.now > on, "{name}: {gesture} ended in the dark");
            assert_eq!(commands(&mut rig), [Command::Wake], "{name}: {gesture}");
            assert_eq!(rig.ui.view(), View::Home, "{name}: {gesture}");
            assert_eq!(rig.ui.screen(), i, "{name}: {gesture}");
        }
    });
}

#[test]
fn a_touch_after_the_light_comes_on_works() {
    screens(|name, i| {
        let mut m = typical();
        let mut rig = Rig::new(i, &m);
        let on = wake_with_a_key(name, &mut rig, &mut m);
        rig.now = on + 10;
        rig.swipe(-90, 0);
        assert_eq!(commands(&mut rig), [Command::SelectHost(1)], "{name}");

        // A repaint of a lit screen does not move the time it lit.
        let t = rig.now;
        type_a_key(&mut m);
        rig.ui.set_model(&m, t);
        rig.ui.refresh(t);
        rig.ui.light_on(t + LIGHT_MS);
        rig.now = t + 10;
        rig.swipe(-90, 0);
        assert_eq!(
            commands(&mut rig),
            [Command::SelectHost(1)],
            "{name}: during a repaint"
        );
    });
}

#[test]
fn a_touch_that_wakes_the_screen_only_wakes_it() {
    screens(|name, i| {
        let mut rig = Rig::new(i, &typical());
        go_dark(name, &mut rig);
        let t = rig.now;
        rig.ui.touch(Some((WIDTH / 2 + 45, HEIGHT / 2)), t);
        rig.ui.refresh(t);
        rig.ui.light_on(t + LIGHT_MS);
        rig.now = t + LIGHT_MS + 10;
        rig.swipe(-90, 0);
        assert_eq!(commands(&mut rig), [Command::Wake], "{name}");
    });
}
