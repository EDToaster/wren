use std::collections::{BTreeMap, BTreeSet};
use wren_core::{
    DynamicConfig, HidReport, KeymapEngine,
    hid::{
        BLE_HID_REPORT_MAP, CONSUMER_REPORT_ID, HID_REPORT_MAP, KEYBOARD_REPORT_ID,
        OVERFLOW_REPORT_ID, RAW_HID_REPORT_ID,
    },
    protocol::{Action, KeyCode as K, USB_RAW_HID_REPORT_SIZE},
};

#[derive(Debug)]
struct Field {
    page: usize,
    min: usize,
    max: usize,
    width: usize,
    count: usize,
    flags: usize,
}

#[derive(Default)]
struct Report {
    application: (usize, usize),
    collection: usize,
    inputs: Vec<Field>,
    output_bits: usize,
}

impl Report {
    fn input_bits(&self) -> usize {
        self.inputs.iter().map(|f| f.width * f.count).sum()
    }

    // Interpret variable bits by their assigned usages and array entries
    // by their values. Do not consult HidReport::contains or its bitmap helpers.
    fn decode_keyboard(&self, bytes: &[u8], keys: &mut BTreeSet<usize>) {
        assert_eq!(self.input_bits(), 8 * bytes.len());
        let mut bit = 0;
        for f in &self.inputs {
            for i in 0..f.count {
                let mut value = 0;
                for shift in 0..f.width {
                    value |= (((bytes[bit / 8] >> (bit % 8)) & 1) as usize) << shift;
                    bit += 1;
                }
                if f.flags & 1 != 0 || value == 0 {
                    continue;
                }
                assert_eq!(f.page, 7);
                let usage = if f.flags & 2 != 0 { f.min + i } else { value };
                assert!((f.min..=f.max).contains(&usage));
                assert!(keys.insert(usage), "duplicate usage {usage}");
            }
        }
    }
}

// Short HID items used by the keyboard, consumer and raw HID collections.
fn parse(mut bytes: &[u8]) -> BTreeMap<u8, Report> {
    let mut reports = BTreeMap::new();
    let (mut id, mut page, mut width, mut count) = (0u8, 0, 0, 0);
    let (mut usage, mut min, mut max) = (0, 0, 0);
    let (mut depth, mut collection, mut application) = (0usize, 0, (0, 0));
    while !bytes.is_empty() {
        let tag = bytes[0];
        let len = [0, 1, 2, 4][(tag & 3) as usize];
        let value = bytes[1..1 + len]
            .iter()
            .rev()
            .fold(0usize, |n, &b| (n << 8) | b as usize);
        bytes = &bytes[1 + len..];
        match tag & 0xfc {
            0x04 => page = value,
            0x08 => usage = value,
            0x18 => min = value,
            0x28 => max = value,
            0x74 => width = value,
            0x94 => count = value,
            0xa0 => {
                if depth == 0 {
                    assert_eq!(value, 1, "top level must be Application");
                    application = (page, usage);
                    collection += 1;
                }
                depth += 1;
            }
            0xc0 => depth = depth.checked_sub(1).expect("unmatched End Collection"),
            0x84 => {
                assert!(depth > 0);
                id = u8::try_from(value).unwrap();
                assert_ne!(id, 0);
                let report = Report {
                    application,
                    collection,
                    ..Default::default()
                };
                assert!(
                    reports.insert(id, report).is_none(),
                    "duplicate report ID {id}"
                );
            }
            0x80 | 0x90 => {
                assert!(depth > 0 && width > 0 && count > 0);
                let report = reports.get_mut(&id).unwrap();
                assert_eq!(report.collection, collection);
                if tag & 0xfc == 0x80 {
                    report.inputs.push(Field {
                        page,
                        min,
                        max,
                        width,
                        count,
                        flags: value,
                    });
                } else {
                    report.output_bits += width * count;
                }
            }
            0x14 | 0x24 | 0x34 | 0x44 | 0x54 | 0x64 => (), // logical/physical bounds and units
            _ => panic!("unsupported item {tag:#x}"),
        }
        if tag & 0x0c == 0 {
            (usage, min, max) = (0, 0, 0);
        } // Local items expire after a Main item.
    }
    assert_eq!(depth, 0, "unclosed collection");
    reports
}

fn maps() -> [&'static [u8]; 2] {
    [HID_REPORT_MAP, BLE_HID_REPORT_MAP]
}

#[test]
fn usb_and_ble_report_contracts() {
    assert_eq!(
        [
            KEYBOARD_REPORT_ID,
            CONSUMER_REPORT_ID,
            RAW_HID_REPORT_ID,
            OVERFLOW_REPORT_ID
        ],
        [1, 2, 3, 4]
    );
    for (transport, map) in maps().into_iter().enumerate() {
        let reports = parse(map);
        assert_eq!(reports.len(), 3 + transport);
        let keyboard = &reports[&KEYBOARD_REPORT_ID];
        let overflow = &reports[&OVERFLOW_REPORT_ID];
        let consumer = &reports[&CONSUMER_REPORT_ID];
        assert_eq!(keyboard.application, (1, 6));
        assert_eq!(overflow.application, (1, 6));
        assert_ne!(keyboard.collection, overflow.collection);
        assert_eq!(keyboard.input_bits(), 8 * HidReport::KEYBOARD_REPORT_LEN);
        assert_eq!(consumer.input_bits(), 8 * HidReport::CONSUMER_REPORT_LEN);
        assert_eq!(overflow.input_bits(), 8 * HidReport::OVERFLOW_REPORT_LEN);
        assert_eq!(overflow.output_bits, 0);
        assert_eq!(overflow.inputs.len(), 1);
        let f = &overflow.inputs[0];
        assert_eq!(
            (f.page, f.min, f.max, f.width, f.count, f.flags),
            (7, 0, 0x67, 1, 104, 2)
        );
        if transport == 1 {
            let raw = &reports[&RAW_HID_REPORT_ID];
            assert_eq!(raw.input_bits(), 8 * USB_RAW_HID_REPORT_SIZE);
            assert_eq!(raw.output_bits, 8 * USB_RAW_HID_REPORT_SIZE);
        }
    }
}

#[test]
fn host_decodes_split_keyboard_across_slot_reuse() {
    let mut c = DynamicConfig::corne_default();
    let usages = [0xe1, 4, 5, 6, 7, 8, 9, 10, 15, 16, 31, 64, 0x67, 42];
    for (p, &k) in usages.iter().enumerate() {
        c.set_key(0, p as u8, Action::key(K::keyboard(k))).unwrap();
    }
    for map in maps() {
        let reports = parse(map);
        let mut engine = KeymapEngine::new();
        let mut held = BTreeSet::new();
        let mut change = |p: usize, pressed: bool, t: u64| {
            let k = usages[p] as usize;
            if pressed {
                assert!(held.insert(k));
            } else {
                assert!(held.remove(&k));
            }
            let out = engine.handle_key_event(p as u8, pressed, t, &c);
            let r = out.last_report().unwrap();
            let mut decoded = BTreeSet::new();
            reports[&KEYBOARD_REPORT_ID].decode_keyboard(&r.keyboard_bytes(), &mut decoded);
            reports[&OVERFLOW_REPORT_ID].decode_keyboard(&r.overflow_bytes(), &mut decoded);
            assert_eq!(decoded, held, "at {t} ms");
        };
        for p in 0..13 {
            change(p, true, p as u64);
        }
        change(3, false, 20);
        change(13, true, 21);
        for p in (0..14).filter(|&p| p != 3) {
            change(p, false, 30 + p as u64);
        }
    }
}

#[test]
fn coalesced_overflow_swap_releases_g_before_shift_and_presses_h_after() {
    use wren_core::{ReportKind, ReportsEnabled, protocol::Modifiers};
    let mut c = DynamicConfig::corne_default();
    for p in 0..8 {
        c.set_key(0, p, Action::key(K::keyboard(p + 4))).unwrap();
    }
    c.set_key(0, 6, Action::key_with_mods(K::G, Modifiers::LSHIFT))
        .unwrap();
    let mut e = KeymapEngine::new();
    for p in 0..7 {
        let _ = e.handle_key_event(p, true, p.into(), &c);
    }
    let before = e.current_report();
    // Both changes happen while suspended: the host misses the G-up snapshot.
    let _ = e.handle_key_event(6, false, 10, &c);
    let _ = e.handle_key_event(7, true, 11, &c);
    for map in maps() {
        let reports = parse(map);
        let mut told = before;
        let mut edges = Vec::new();
        while let Some((kind, next)) = e.current_report().next_report(&told, ReportsEnabled::ALL) {
            if kind == ReportKind::Overflow {
                let mut keys = BTreeSet::new();
                reports[&KEYBOARD_REPORT_ID].decode_keyboard(&told.keyboard_bytes(), &mut keys);
                reports[&OVERFLOW_REPORT_ID].decode_keyboard(&next.overflow_bytes(), &mut keys);
                let down = |k: K| keys.contains(&(k.0 as usize));
                edges.push((down(K::G), down(K::H), down(K::LSHIFT)));
            }
            told = next;
        }
        assert_eq!(edges, [(false, false, true), (false, true, false)]);
        assert_eq!(told, e.current_report());
    }
}
