//! HID report descriptors and report IDs, shared by USB and BLE.
//!
//! - USB interface 0 serves [`HID_REPORT_MAP`]: keyboard (report ID 1),
//!   consumer control (report ID 2) and the overflow key bitmap (report
//!   ID 4).
//! - USB interface 1 serves [`RAW_HID_REPORT_MAP`]: the vendor Raw HID RPC
//!   collection, without a report ID.
//! - The BLE HOGP service serves [`BLE_HID_REPORT_MAP`]: the interface 0
//!   descriptor followed by the Raw HID collection as report ID 3, so WebHID
//!   reaches the RPC channel with `sendReport(3, ...)` over BLE too. USB
//!   keeps the two interfaces separate, so a USB host never sees two
//!   `0xFF60 / 0x61` collections.

use crate::HidReport;
use crate::protocol::USB_RAW_HID_REPORT_SIZE;

/// Report ID of the keyboard input and LED output reports.
pub const KEYBOARD_REPORT_ID: u8 = 1;
/// Report ID of the consumer control input report.
pub const CONSUMER_REPORT_ID: u8 = 2;
/// Report ID of the vendor Raw HID RPC input and output reports in
/// [`BLE_HID_REPORT_MAP`]. USB interface 1 carries them without a report ID.
pub const RAW_HID_REPORT_ID: u8 = 3;
/// Report ID of the overflow key bitmap input report
/// ([`HidReport::overflow_bytes`]).
pub const OVERFLOW_REPORT_ID: u8 = 4;

/// Keyboard, consumer control and overflow report descriptor of USB
/// interface 0. The BLE HOGP Report Map, [`BLE_HID_REPORT_MAP`], starts with
/// the same bytes.
///
/// - Report ID 1 input: modifiers (8 bits), reserved byte, six key usages.
/// - Report ID 1 output: Num / Caps / Scroll Lock, Compose, Kana LEDs and
///   3 padding bits.
/// - Report ID 2 input: one 16-bit Consumer page usage, `0x0000..=0x03FF`.
/// - Report ID 4 input: a bitmap of Keyboard page usages `0x00..=0x67`, one
///   bit each, for held keys that did not fit in report ID 1. It is a
///   Keyboard collection of its own, so a host that ignores it still reads
///   report ID 1 as before.
#[rustfmt::skip]
pub const HID_REPORT_MAP: &[u8] = &[
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x06,       // Usage (Keyboard)
    0xA1, 0x01,       // Collection (Application)
    0x85, KEYBOARD_REPORT_ID, //   Report ID (1)
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0,       //   Usage Minimum (Left Control)
    0x29, 0xE7,       //   Usage Maximum (Right GUI)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x08,       //   Report Count (8)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): modifiers
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x01,       //   Input (Constant): reserved byte
    0x05, 0x08,       //   Usage Page (LEDs)
    0x19, 0x01,       //   Usage Minimum (Num Lock)
    0x29, 0x05,       //   Usage Maximum (Kana)
    0x95, 0x05,       //   Report Count (5)
    0x75, 0x01,       //   Report Size (1)
    0x91, 0x02,       //   Output (Data, Variable, Absolute): LEDs
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x03,       //   Report Size (3)
    0x91, 0x01,       //   Output (Constant): LED padding
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0x00,       //   Usage Minimum (0)
    0x2A, 0xFF, 0x00, //   Usage Maximum (255)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, 0x06,       //   Report Count (6)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x00,       //   Input (Data, Array, Absolute): key usages
    0xC0,             // End Collection
    0x05, 0x0C,       // Usage Page (Consumer)
    0x09, 0x01,       // Usage (Consumer Control)
    0xA1, 0x01,       // Collection (Application)
    0x85, CONSUMER_REPORT_ID, //   Report ID (2)
    0x19, 0x00,       //   Usage Minimum (0)
    0x2A, 0xFF, 0x03, //   Usage Maximum (0x03FF)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x03, //   Logical Maximum (0x03FF)
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x10,       //   Report Size (16)
    0x81, 0x00,       //   Input (Data, Array, Absolute): consumer usage
    0xC0,             // End Collection
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x06,       // Usage (Keyboard)
    0xA1, 0x01,       // Collection (Application)
    0x85, OVERFLOW_REPORT_ID, //   Report ID (4)
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0x00,       //   Usage Minimum (0)
    0x29, OVERFLOW_USAGE_MAX, // Usage Maximum (0x67)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, HidReport::OVERFLOW_USAGES, // Report Count (104)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): key bitmap
    0xC0,             // End Collection
];

/// Vendor Raw HID report descriptor for the configurator RPC: usage page
/// `0xFF60`, usage `0x61`, one 64-byte input and one 64-byte output report,
/// no report ID.
#[rustfmt::skip]
pub const RAW_HID_REPORT_MAP: &[u8] = &[
    0x06, 0x60, 0xFF, // Usage Page (Vendor 0xFF60)
    0x09, 0x61,       // Usage (0x61)
    0xA1, 0x01,       // Collection (Application)
    0x09, 0x62,       //   Usage (0x62)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, USB_RAW_HID_REPORT_SIZE as u8, // Report Count (64)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x02,       //   Input (Data, Variable, Absolute)
    0x09, 0x63,       //   Usage (0x63)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, USB_RAW_HID_REPORT_SIZE as u8, // Report Count (64)
    0x75, 0x08,       //   Report Size (8)
    0x91, 0x02,       //   Output (Data, Variable, Absolute)
    0xC0,             // End Collection
];

/// BLE HOGP Report Map: [`HID_REPORT_MAP`] byte for byte, followed by the
/// vendor Raw HID collection of [`RAW_HID_REPORT_MAP`] with report ID 3
/// ([`RAW_HID_REPORT_ID`]) added.
///
/// - Report ID 1 input / output, report ID 2 input and report ID 4 input: as
///   in [`HID_REPORT_MAP`].
/// - Report ID 3 input (usage `0x62`) and output (usage `0x63`): 64 bytes
///   each, one `wren_protocol::framing` chunk per report, on usage page
///   `0xFF60`, usage `0x61`.
#[rustfmt::skip]
pub const BLE_HID_REPORT_MAP: &[u8] = &[
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x06,       // Usage (Keyboard)
    0xA1, 0x01,       // Collection (Application)
    0x85, KEYBOARD_REPORT_ID, //   Report ID (1)
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0xE0,       //   Usage Minimum (Left Control)
    0x29, 0xE7,       //   Usage Maximum (Right GUI)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, 0x08,       //   Report Count (8)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): modifiers
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x01,       //   Input (Constant): reserved byte
    0x05, 0x08,       //   Usage Page (LEDs)
    0x19, 0x01,       //   Usage Minimum (Num Lock)
    0x29, 0x05,       //   Usage Maximum (Kana)
    0x95, 0x05,       //   Report Count (5)
    0x75, 0x01,       //   Report Size (1)
    0x91, 0x02,       //   Output (Data, Variable, Absolute): LEDs
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x03,       //   Report Size (3)
    0x91, 0x01,       //   Output (Constant): LED padding
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0x00,       //   Usage Minimum (0)
    0x2A, 0xFF, 0x00, //   Usage Maximum (255)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, 0x06,       //   Report Count (6)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x00,       //   Input (Data, Array, Absolute): key usages
    0xC0,             // End Collection
    0x05, 0x0C,       // Usage Page (Consumer)
    0x09, 0x01,       // Usage (Consumer Control)
    0xA1, 0x01,       // Collection (Application)
    0x85, CONSUMER_REPORT_ID, //   Report ID (2)
    0x19, 0x00,       //   Usage Minimum (0)
    0x2A, 0xFF, 0x03, //   Usage Maximum (0x03FF)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x03, //   Logical Maximum (0x03FF)
    0x95, 0x01,       //   Report Count (1)
    0x75, 0x10,       //   Report Size (16)
    0x81, 0x00,       //   Input (Data, Array, Absolute): consumer usage
    0xC0,             // End Collection
    0x05, 0x01,       // Usage Page (Generic Desktop)
    0x09, 0x06,       // Usage (Keyboard)
    0xA1, 0x01,       // Collection (Application)
    0x85, OVERFLOW_REPORT_ID, //   Report ID (4)
    0x05, 0x07,       //   Usage Page (Keyboard/Keypad)
    0x19, 0x00,       //   Usage Minimum (0)
    0x29, OVERFLOW_USAGE_MAX, // Usage Maximum (0x67)
    0x15, 0x00,       //   Logical Minimum (0)
    0x25, 0x01,       //   Logical Maximum (1)
    0x75, 0x01,       //   Report Size (1)
    0x95, HidReport::OVERFLOW_USAGES, // Report Count (104)
    0x81, 0x02,       //   Input (Data, Variable, Absolute): key bitmap
    0xC0,             // End Collection
    0x06, 0x60, 0xFF, // Usage Page (Vendor 0xFF60)
    0x09, 0x61,       // Usage (0x61)
    0xA1, 0x01,       // Collection (Application)
    0x85, RAW_HID_REPORT_ID, //   Report ID (3)
    0x09, 0x62,       //   Usage (0x62)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, USB_RAW_HID_REPORT_SIZE as u8, // Report Count (64)
    0x75, 0x08,       //   Report Size (8)
    0x81, 0x02,       //   Input (Data, Variable, Absolute)
    0x09, 0x63,       //   Usage (0x63)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x95, USB_RAW_HID_REPORT_SIZE as u8, // Report Count (64)
    0x75, 0x08,       //   Report Size (8)
    0x91, 0x02,       //   Output (Data, Variable, Absolute)
    0xC0,             // End Collection
];

/// `a[start..start + b.len()] == b`, usable in constant evaluation.
const fn bytes_at(a: &[u8], start: usize, b: &[u8]) -> bool {
    if a.len() < start + b.len() {
        return false;
    }
    let mut i = 0;
    while i < b.len() {
        if a[start + i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// The descriptor is a well-formed sequence of short HID items: every item's
/// data fits, collections are balanced, and nothing trails the last one.
const fn well_formed(desc: &[u8]) -> bool {
    let mut i = 0;
    let mut depth = 0usize;
    while i < desc.len() {
        let prefix = desc[i];
        if prefix == 0xFE {
            // Long items are never used here.
            return false;
        }
        let size = match prefix & 0x03 {
            3 => 4,
            n => n as usize,
        };
        match prefix & 0xFC {
            0xA0 => depth += 1,
            0xC0 => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            _ => {}
        }
        i += 1 + size;
    }
    i == desc.len() && depth == 0
}

const _: () = {
    assert!(well_formed(HID_REPORT_MAP));
    assert!(well_formed(RAW_HID_REPORT_MAP));
    assert!(well_formed(BLE_HID_REPORT_MAP));
};

// The BLE Report Map is exactly the USB keyboard + consumer + overflow
// descriptor, then
// the USB Raw HID collection with `Report ID (3)` inserted right after its
// `Collection (Application)` item, so the three can never drift apart.
const _: () = {
    const RAW_HEAD: usize = 7; // Usage Page (3) + Usage (2) + Collection (2)
    let hid = HID_REPORT_MAP.len();
    let raw = RAW_HID_REPORT_MAP.len();
    assert!(BLE_HID_REPORT_MAP.len() == hid + raw + 2);
    assert!(bytes_at(BLE_HID_REPORT_MAP, 0, HID_REPORT_MAP));
    let (raw_head, raw_body) = RAW_HID_REPORT_MAP.split_at(RAW_HEAD);
    assert!(bytes_at(
        raw_head,
        0,
        &[0x06, 0x60, 0xFF, 0x09, 0x61, 0xA1, 0x01]
    ));
    assert!(bytes_at(BLE_HID_REPORT_MAP, hid, raw_head));
    assert!(bytes_at(
        BLE_HID_REPORT_MAP,
        hid + RAW_HEAD,
        &[0x85, RAW_HID_REPORT_ID]
    ));
    assert!(bytes_at(BLE_HID_REPORT_MAP, hid + RAW_HEAD + 2, raw_body));
    let ids = [
        KEYBOARD_REPORT_ID,
        CONSUMER_REPORT_ID,
        RAW_HID_REPORT_ID,
        OVERFLOW_REPORT_ID,
    ];
    let mut i = 0;
    while i < ids.len() {
        let mut j = i + 1;
        while j < ids.len() {
            assert!(ids[i] != ids[j]);
            j += 1;
        }
        i += 1;
    }
};

const _: () = {
    assert!(USB_RAW_HID_REPORT_SIZE == 64);
    assert!(crate::protocol::constants::USB_RAW_HID_USAGE_PAGE == 0xFF60);
    assert!(crate::protocol::constants::USB_RAW_HID_USAGE == 0x61);
};

/// Highest usage in the overflow bitmap.
const OVERFLOW_USAGE_MAX: u8 = HidReport::OVERFLOW_USAGES - 1;

// The overflow collection is exactly the bitmap `HidReport` fills: one bit
// per usage, no padding, within a one-byte Report Count.
const _: () = {
    assert!(OVERFLOW_USAGE_MAX == 0x67);
    assert!(HidReport::OVERFLOW_USAGES as usize == HidReport::OVERFLOW_REPORT_LEN * 8);
};
