//! One virtual panel per WebAssembly instance. The browser writes the fixed
//! name buffer and reads the RGBA buffer; neither takes a pointer from JS.
use std::cell::{Cell, RefCell};

use wren_ui::{
    Command, HEIGHT, HOSTS, HostLink, LAYERS, SCREENS, Target, WIDTH,
    fixtures::{Rig, STATES, typical},
};

thread_local! {
    static RIG: RefCell<Rig> = RefCell::new(Rig::new(0, &typical()));
    static NAMES: RefCell<[u8; HOSTS * 10 + LAYERS * 6]> = const { RefCell::new([0; HOSTS * 10 + LAYERS * 6]) };
    /// The place waiting for a new computer and how it was before.
    static UNPAIRED: Cell<Option<(u8, HostLink)>> = const { Cell::new(None) };
    static PIXELS: RefCell<Vec<u8>> = RefCell::new(vec![255; WIDTH as usize * HEIGHT as usize * 4]);
}

#[unsafe(no_mangle)]
pub extern "C" fn screen_count() -> usize {
    SCREENS.len()
}

#[unsafe(no_mangle)]
pub extern "C" fn screen_name(index: usize) -> *const u8 {
    SCREENS[index].name().as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn screen_name_len(index: usize) -> usize {
    SCREENS[index].name().len()
}

#[unsafe(no_mangle)]
pub extern "C" fn reset(screen: u8, preset: usize) {
    let name = [
        "base",
        "right-lost",
        "left-low",
        "typing",
        "switcher-pairing",
    ][preset];
    let (_, make) = STATES.iter().find(|(n, _)| *n == name).unwrap();
    let mut rig = make(screen);
    // Fixtures start far from zero so transitions have already finished.
    // Count idle time from the moment the preview starts instead.
    rig.ui.touch(None, rig.now);
    RIG.set(rig);
    UNPAIRED.set(None);
}

#[unsafe(no_mangle)]
pub extern "C" fn names() -> *mut u8 {
    NAMES.with_borrow_mut(|bytes| bytes.as_mut_ptr())
}

fn name(bytes: &[u8]) -> &str {
    str::from_utf8(bytes)
        .unwrap_or_default()
        .trim_end_matches('\0')
}

#[unsafe(no_mangle)]
pub extern "C" fn set_model(layers: u8, brightness: u8, minutes: u8) {
    RIG.with_borrow_mut(|r| {
        let mut m = r.ui.model().clone();
        m.layer_count = layers.clamp(1, LAYERS as u8);
        NAMES.with_borrow(|bytes| {
            let (hosts, layers) = bytes.split_at(HOSTS * 10);
            for (h, b) in m.hosts.iter_mut().zip(hosts.as_chunks::<10>().0) {
                h.name = name(b).try_into().unwrap_or_default();
            }
            for (l, b) in m.layer_names.iter_mut().zip(layers.as_chunks::<6>().0) {
                *l = name(b).try_into().unwrap_or_default();
            }
        });
        r.ui.set_backlight(brightness, minutes);
        r.set(&m);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn set_keys(keys: u64) {
    RIG.with_borrow_mut(|r| {
        let mut m = r.ui.model().clone();
        m.keys = keys;
        r.set(&m);
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn touch(x: i16, y: i16) {
    RIG.with_borrow_mut(|r| if x < 0 { r.lift() } else { r.press(x, y) });
}

/// Keyboard equivalents use the design's own hit boxes, not fixed coordinates.
#[unsafe(no_mangle)]
pub extern "C" fn key(key: u8) {
    RIG.with_borrow_mut(|r| match key {
        0 => r.swipe(-90, 0),
        1 => r.swipe(90, 0),
        2 => r.swipe(0, -90),
        3 => r.swipe(0, 90),
        _ => {
            let target = r.ui.scene().targets().iter().rev().find(|(_, t)| match t {
                Target::Alert | Target::Layer | Target::Lock(1) => key == 4,
                Target::Host(i) => key == 5 + i,
                _ => false,
            });
            if let Some(&(area, _)) = target {
                r.tap_in(area);
            }
        }
    });
}

/// Service a deadline or an input event. Return the delay to the next wake,
/// or -1 when the browser can stop scheduling frames.
#[unsafe(no_mangle)]
pub extern "C" fn advance(ms: u32) -> i32 {
    RIG.with_borrow_mut(|r| {
        r.now += u64::from(ms);
        r.settle().map_or(-1, |at| (at - r.now) as i32)
    })
}

/// Puts back the place that was waiting for a new computer as it was.
fn stop_pairing(m: &mut wren_ui::Model) {
    let before = UNPAIRED.take();
    for (i, h) in (0..).zip(&mut m.hosts) {
        if h.link == HostLink::Pairing {
            h.link = before
                .filter(|(at, _)| *at == i)
                .map_or(HostLink::Empty, |(_, link)| link);
        }
    }
}

/// Stand in for the firmware, then return the command tag and argument.
#[unsafe(no_mangle)]
pub extern "C" fn take_command() -> u32 {
    RIG.with_borrow_mut(|r| {
        let Some(c) = r.ui.next_command() else {
            return 0;
        };
        let mut m = r.ui.model().clone();
        let (tag, arg) = match c {
            Command::SelectHost(i) => {
                m.host = i;
                stop_pairing(&mut m);
                (1, i)
            }
            Command::Pair(i) => {
                stop_pairing(&mut m);
                let link = &mut m.hosts[usize::from(i)].link;
                UNPAIRED.set(Some((i, *link)));
                *link = HostLink::Pairing;
                (2, i)
            }
            Command::StopPairing => {
                stop_pairing(&mut m);
                (5, 0)
            }
            Command::LockLayer(i) => {
                (m.layer, m.locked) = (i, i);
                (3, i)
            }
            Command::SaveScreen(i) => (4, i),
            Command::Wake => (6, 0),
        };
        r.set(&m);
        (tag << 8) | u32::from(arg)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn backlight() -> u8 {
    RIG.with_borrow(|r| r.ui.backlight(r.now))
}

#[unsafe(no_mangle)]
pub extern "C" fn pixels() -> *const u8 {
    RIG.with_borrow(|r| {
        PIXELS.with_borrow_mut(|rgba| {
            for (c, p) in r.panel.iter().zip(rgba.as_chunks_mut::<4>().0) {
                p[..3].copy_from_slice(&c.rgb8());
            }
            rgba.as_ptr()
        })
    })
}

#[test]
fn idle_time_starts_when_the_preview_opens_not_at_the_fixture_epoch() {
    reset(0, 0);
    set_model(3, 70, 1);
    advance(59_999);
    assert_eq!(backlight(), 70);
    assert_eq!(advance(1), -1);
    assert_eq!(backlight(), 0);
    touch(180, 100);
    touch(80, 100);
    touch(-1, -1);
    assert_eq!(backlight(), 70);
    assert_eq!(take_command(), 0x600, "first swipe just wakes the screen");
    assert_eq!(take_command(), 0);
    touch(180, 100);
    touch(80, 100);
    touch(-1, -1);
    assert_eq!(take_command(), 0x101, "second swipe selects Bluetooth 1");
}
