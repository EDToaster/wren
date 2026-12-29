/**
 * Wire constants shared with `crates/wren-protocol` and `docs/protocol.md`.
 * Any change here MUST be mirrored in the Rust crate and the spec.
 */

export const PROTOCOL_VERSION = 1;

export const MAX_KEYS = 64;
export const MAX_LAYERS = 8;
export const MAX_HOLD_TAP_PROFILES = 8;
export const MAX_COMBOS = 16;
export const MAX_COMBO_KEYS = 4;
export const MAX_BT_PROFILES = 4;
/** Reassembled postcard RPC message limit (bytes). */
export const MAX_RPC_PAYLOAD = 512;

/** Number of physical key positions on the 6-column Corne. */
export const CORNE_KEY_COUNT = 42;

// ---- USB / WebHID ----------------------------------------------------------
export const USB_VID = 0x1209;
export const USB_PID = 0x5752;
export const USB_RAW_HID_USAGE_PAGE = 0xff60;
export const USB_RAW_HID_USAGE = 0x61;
export const USB_RAW_HID_REPORT_SIZE = 64;

// ---- BLE GATT --------------------------------------------------------------
/** Base: `5752454e-XXXX-4000-8000-00805f9b34fb` (`5752454E` = ASCII "WREN"). */
export const wrenUuid = (short: number): string =>
  `5752454e-${short.toString(16).padStart(4, "0")}-4000-8000-00805f9b34fb`;

export const BLE_CONFIG_SERVICE_UUID = "5752454e-0001-4000-8000-00805f9b34fb";
export const BLE_CONFIG_RPC_RX_UUID = "5752454e-0002-4000-8000-00805f9b34fb";
export const BLE_CONFIG_RPC_TX_UUID = "5752454e-0003-4000-8000-00805f9b34fb";
export const BLE_SPLIT_SERVICE_UUID = "5752454e-0100-4000-8000-00805f9b34fb";
export const BLE_SPLIT_PERIPHERAL_TO_CENTRAL_UUID = "5752454e-0101-4000-8000-00805f9b34fb";
export const BLE_SPLIT_CENTRAL_TO_PERIPHERAL_UUID = "5752454e-0102-4000-8000-00805f9b34fb";

// ---- Chunked framing -------------------------------------------------------
export const FRAME_HEADER_LEN = 4;
export const MAX_TOTAL_CHUNKS = 16;
/** Upper bound on BLE chunk size: `min(att_mtu - 3, 244)`. */
export const BLE_MAX_CHUNK_SIZE = 244;
/** Default ATT MTU (23) yields 20-byte packets. */
export const BLE_DEFAULT_ATT_MTU = 23;

// ---- Modifiers bitmask -----------------------------------------------------
export const MOD_LCTRL = 0x01;
export const MOD_LSHIFT = 0x02;
export const MOD_LALT = 0x04;
export const MOD_LGUI = 0x08;
export const MOD_RCTRL = 0x10;
export const MOD_RSHIFT = 0x20;
export const MOD_RALT = 0x40;
export const MOD_RGUI = 0x80;

/** Consumer page usages are encoded as `0x8000 | usage_id`. */
export const CONSUMER_FLAG = 0x8000;

/** Battery percentage sentinel meaning "unknown". */
export const BATTERY_UNKNOWN = 255;

/** Base BLE connection interval on the split link (ms) before subrating. */
export const SPLIT_BASE_INTERVAL_MS = 7.5;

/**
 * Connection events between check-ins of an idle half behind a dongle, for
 * the subrate factor of its tier (`SplitPace::split`): the factor times the
 * split link's peripheral latency of 4, plus one, up to the BLE limit of 500.
 */
export const halfCheckInEvents = (factor: number): number => Math.min(500, Math.max(1, factor) * 5);
