/**
 * HID keycode table: USB HID Usage Page 0x07 (Keyboard/Keypad, 0x00..=0xE7)
 * plus a curated set of Consumer Page 0x0C usages encoded as `0x8000 | usage`.
 */
import { CONSUMER_FLAG } from "./constants";

export type KeyCategory =
  | "Letters"
  | "Numbers"
  | "Symbols"
  | "Editing"
  | "Navigation"
  | "Function"
  | "Modifiers"
  | "Keypad"
  | "Media"
  | "System"
  | "International"
  | "Other";

export const KEY_CATEGORIES: readonly KeyCategory[] = [
  "Letters",
  "Numbers",
  "Symbols",
  "Editing",
  "Navigation",
  "Modifiers",
  "Function",
  "Media",
  "Keypad",
  "System",
  "International",
  "Other",
];

export interface KeyCodeInfo {
  code: number;
  /** ZMK-style identifier, e.g. `BSPC`, `LGUI`, `C_PLAY_PAUSE`. */
  id: string;
  /** Short keycap label, e.g. `ESC`, `SPC`, `;`. */
  label: string;
  /** Human-readable name for tooltips and search. */
  name: string;
  category: KeyCategory;
  /** Character produced with Shift held (for symbol rendering). */
  shifted?: string;
  /** Extra search terms. */
  aliases?: string[];
}

const T: KeyCodeInfo[] = [];

function k(
  code: number,
  id: string,
  label: string,
  name: string,
  category: KeyCategory,
  extra: Partial<Pick<KeyCodeInfo, "shifted" | "aliases">> = {},
): void {
  T.push({ code, id, label, name, category, ...extra });
}

// ---- Usage page 0x07 -------------------------------------------------------
k(0x00, "NONE", "NONE", "No event", "Other");
k(0x01, "ERR_ROLLOVER", "ROLL", "Error roll-over", "Other");
k(0x02, "POST_FAIL", "POST", "POST fail", "Other");
k(0x03, "ERR_UNDEF", "UNDEF", "Error undefined", "Other");
for (let i = 0; i < 26; i++) {
  const ch = String.fromCharCode(65 + i);
  k(0x04 + i, ch, ch, `Letter ${ch}`, "Letters");
}
const NUM_SHIFT = ["!", "@", "#", "$", "%", "^", "&", "*", "(", ")"];
for (let i = 0; i < 10; i++) {
  const d = (i + 1) % 10;
  k(0x1e + i, `N${d}`, String(d), `Number ${d}`, "Numbers", { shifted: NUM_SHIFT[i], aliases: [`${d}`] });
}
k(0x28, "RET", "ENT", "Enter / Return", "Editing", { aliases: ["ENTER", "RETURN"] });
k(0x29, "ESC", "ESC", "Escape", "Editing", { aliases: ["ESCAPE"] });
k(0x2a, "BSPC", "BSPC", "Backspace", "Editing", { aliases: ["BACKSPACE"] });
k(0x2b, "TAB", "TAB", "Tab", "Editing");
k(0x2c, "SPACE", "SPC", "Space", "Editing", { aliases: ["SPACE", "SPC"] });
k(0x2d, "MINUS", "-", "Minus / Underscore", "Symbols", { shifted: "_", aliases: ["DASH", "UNDERSCORE"] });
k(0x2e, "EQUAL", "=", "Equal / Plus", "Symbols", { shifted: "+", aliases: ["PLUS"] });
k(0x2f, "LBKT", "[", "Left bracket", "Symbols", { shifted: "{", aliases: ["LEFT_BRACKET", "LBRC"] });
k(0x30, "RBKT", "]", "Right bracket", "Symbols", { shifted: "}", aliases: ["RIGHT_BRACKET", "RBRC"] });
k(0x31, "BSLH", "\\", "Backslash / Pipe", "Symbols", { shifted: "|", aliases: ["BACKSLASH", "PIPE"] });
k(0x32, "NON_US_HASH", "#~", "Non-US hash", "International");
k(0x33, "SEMI", ";", "Semicolon / Colon", "Symbols", { shifted: ":", aliases: ["SEMICOLON", "COLON"] });
k(0x34, "SQT", "'", "Quote / Double quote", "Symbols", { shifted: '"', aliases: ["SINGLE_QUOTE", "APOS", "DQT"] });
k(0x35, "GRAVE", "`", "Grave / Tilde", "Symbols", { shifted: "~", aliases: ["TILDE", "BACKTICK"] });
k(0x36, "COMMA", ",", "Comma / Less than", "Symbols", { shifted: "<", aliases: ["LT"] });
k(0x37, "DOT", ".", "Period / Greater than", "Symbols", { shifted: ">", aliases: ["PERIOD", "GT"] });
k(0x38, "FSLH", "/", "Slash / Question", "Symbols", { shifted: "?", aliases: ["SLASH", "QUESTION"] });
k(0x39, "CAPS", "CAPS", "Caps Lock", "Editing", { aliases: ["CAPSLOCK"] });
for (let i = 0; i < 12; i++) k(0x3a + i, `F${i + 1}`, `F${i + 1}`, `F${i + 1}`, "Function");
k(0x46, "PSCRN", "PSCR", "Print Screen", "System", { aliases: ["PRINTSCREEN"] });
k(0x47, "SLCK", "SLCK", "Scroll Lock", "System");
k(0x48, "PAUSE_BREAK", "PAUS", "Pause / Break", "System");
k(0x49, "INS", "INS", "Insert", "Editing", { aliases: ["INSERT"] });
k(0x4a, "HOME", "HOME", "Home", "Navigation");
k(0x4b, "PG_UP", "PGUP", "Page Up", "Navigation");
k(0x4c, "DEL", "DEL", "Delete", "Editing", { aliases: ["DELETE"] });
k(0x4d, "END", "END", "End", "Navigation");
k(0x4e, "PG_DN", "PGDN", "Page Down", "Navigation");
k(0x4f, "RIGHT", "→", "Right arrow", "Navigation", { aliases: ["RIGHT_ARROW"] });
k(0x50, "LEFT", "←", "Left arrow", "Navigation", { aliases: ["LEFT_ARROW"] });
k(0x51, "DOWN", "↓", "Down arrow", "Navigation", { aliases: ["DOWN_ARROW"] });
k(0x52, "UP", "↑", "Up arrow", "Navigation", { aliases: ["UP_ARROW"] });
k(0x53, "KP_NUM", "NLCK", "Num Lock", "Keypad", { aliases: ["NUMLOCK"] });
k(0x54, "KP_SLASH", "KP/", "Keypad /", "Keypad");
k(0x55, "KP_MULTIPLY", "KP*", "Keypad *", "Keypad");
k(0x56, "KP_MINUS", "KP-", "Keypad -", "Keypad");
k(0x57, "KP_PLUS", "KP+", "Keypad +", "Keypad");
k(0x58, "KP_ENTER", "KPEN", "Keypad Enter", "Keypad");
for (let i = 0; i < 9; i++) k(0x59 + i, `KP_N${i + 1}`, `KP${i + 1}`, `Keypad ${i + 1}`, "Keypad");
k(0x62, "KP_N0", "KP0", "Keypad 0", "Keypad");
k(0x63, "KP_DOT", "KP.", "Keypad .", "Keypad");
k(0x64, "NON_US_BSLH", "\\|", "Non-US backslash", "International");
k(0x65, "K_APP", "APP", "Application / Menu", "System", { aliases: ["MENU", "COMPOSE"] });
k(0x66, "K_POWER", "PWR", "Power (keyboard page)", "System");
k(0x67, "KP_EQUAL", "KP=", "Keypad =", "Keypad");
for (let i = 0; i < 12; i++) k(0x68 + i, `F${i + 13}`, `F${i + 13}`, `F${i + 13}`, "Function");
k(0x74, "K_EXEC", "EXEC", "Execute", "System");
k(0x75, "K_HELP", "HELP", "Help", "System");
k(0x76, "K_MENU", "MENU", "Menu", "System");
k(0x77, "K_SELECT", "SEL", "Select", "System");
k(0x78, "K_STOP", "STOP", "Stop", "System");
k(0x79, "K_AGAIN", "AGN", "Again", "System");
k(0x7a, "K_UNDO", "UNDO", "Undo", "Editing");
k(0x7b, "K_CUT", "CUT", "Cut", "Editing");
k(0x7c, "K_COPY", "COPY", "Copy", "Editing");
k(0x7d, "K_PASTE", "PSTE", "Paste", "Editing");
k(0x7e, "K_FIND", "FIND", "Find", "Editing");
k(0x7f, "K_MUTE", "KMUT", "Mute (keyboard page)", "Media");
k(0x80, "K_VOL_UP", "KVL+", "Volume up (keyboard page)", "Media");
k(0x81, "K_VOL_DN", "KVL-", "Volume down (keyboard page)", "Media");
k(0x82, "LOCKING_CAPS", "LCAP", "Locking Caps Lock", "Other");
k(0x83, "LOCKING_NUM", "LNUM", "Locking Num Lock", "Other");
k(0x84, "LOCKING_SCROLL", "LSCR", "Locking Scroll Lock", "Other");
k(0x85, "KP_COMMA", "KP,", "Keypad ,", "Keypad");
k(0x86, "KP_EQUAL_AS400", "KP=4", "Keypad = (AS/400)", "Keypad");
for (let i = 0; i < 9; i++) k(0x87 + i, `INT${i + 1}`, `INT${i + 1}`, `International ${i + 1}`, "International");
for (let i = 0; i < 9; i++) k(0x90 + i, `LANG${i + 1}`, `LNG${i + 1}`, `Language ${i + 1}`, "International");
k(0x99, "ALT_ERASE", "AERS", "Alternate Erase", "Other");
k(0x9a, "SYSREQ", "SYSR", "SysReq / Attention", "System");
k(0x9b, "K_CANCEL", "CNCL", "Cancel", "System");
k(0x9c, "CLEAR", "CLR", "Clear", "System");
k(0x9d, "PRIOR", "PRIO", "Prior", "Other");
k(0x9e, "RET2", "RET2", "Return (alt)", "Other");
k(0x9f, "SEPARATOR", "SEP", "Separator", "Other");
k(0xa0, "OUT", "OUT", "Out", "Other");
k(0xa1, "OPER", "OPER", "Oper", "Other");
k(0xa2, "CLEAR_AGAIN", "CLRA", "Clear / Again", "Other");
k(0xa3, "CRSEL", "CRSL", "CrSel / Props", "Other");
k(0xa4, "EXSEL", "EXSL", "ExSel", "Other");
const KP_EXT: [number, string, string, string][] = [
  [0xb0, "KP_00", "KP00", "Keypad 00"],
  [0xb1, "KP_000", "K000", "Keypad 000"],
  [0xb2, "THOUSANDS_SEP", "1000", "Thousands separator"],
  [0xb3, "DECIMAL_SEP", "DSEP", "Decimal separator"],
  [0xb4, "CURRENCY_UNIT", "CUR", "Currency unit"],
  [0xb5, "CURRENCY_SUB", "CURS", "Currency sub-unit"],
  [0xb6, "KP_LPAR", "KP(", "Keypad ("],
  [0xb7, "KP_RPAR", "KP)", "Keypad )"],
  [0xb8, "KP_LBRC", "KP{", "Keypad {"],
  [0xb9, "KP_RBRC", "KP}", "Keypad }"],
  [0xba, "KP_TAB", "KPTB", "Keypad Tab"],
  [0xbb, "KP_BSPC", "KPBS", "Keypad Backspace"],
  [0xbc, "KP_A", "KPA", "Keypad A"],
  [0xbd, "KP_B", "KPB", "Keypad B"],
  [0xbe, "KP_C", "KPC", "Keypad C"],
  [0xbf, "KP_D", "KPD", "Keypad D"],
  [0xc0, "KP_E", "KPE", "Keypad E"],
  [0xc1, "KP_F", "KPF", "Keypad F"],
  [0xc2, "KP_XOR", "KPXR", "Keypad XOR"],
  [0xc3, "KP_CARET", "KP^", "Keypad ^"],
  [0xc4, "KP_PERCENT", "KP%", "Keypad %"],
  [0xc5, "KP_LT", "KP<", "Keypad <"],
  [0xc6, "KP_GT", "KP>", "Keypad >"],
  [0xc7, "KP_AMP", "KP&", "Keypad &"],
  [0xc8, "KP_AMPAMP", "K&&", "Keypad &&"],
  [0xc9, "KP_PIPE", "KP|", "Keypad |"],
  [0xca, "KP_PIPEPIPE", "K||", "Keypad ||"],
  [0xcb, "KP_COLON", "KP:", "Keypad :"],
  [0xcc, "KP_HASH", "KP#", "Keypad #"],
  [0xcd, "KP_SPACE", "KPSP", "Keypad Space"],
  [0xce, "KP_AT", "KP@", "Keypad @"],
  [0xcf, "KP_BANG", "KP!", "Keypad !"],
  [0xd0, "KP_MEM_STORE", "MS", "Keypad Memory Store"],
  [0xd1, "KP_MEM_RECALL", "MR", "Keypad Memory Recall"],
  [0xd2, "KP_MEM_CLEAR", "MC", "Keypad Memory Clear"],
  [0xd3, "KP_MEM_ADD", "M+", "Keypad Memory Add"],
  [0xd4, "KP_MEM_SUB", "M-", "Keypad Memory Subtract"],
  [0xd5, "KP_MEM_MUL", "M*", "Keypad Memory Multiply"],
  [0xd6, "KP_MEM_DIV", "M/", "Keypad Memory Divide"],
  [0xd7, "KP_PLUSMINUS", "KP±", "Keypad +/-"],
  [0xd8, "KP_CLEAR", "KPCL", "Keypad Clear"],
  [0xd9, "KP_CLEAR_ENTRY", "KPCE", "Keypad Clear Entry"],
  [0xda, "KP_BIN", "BIN", "Keypad Binary"],
  [0xdb, "KP_OCT", "OCT", "Keypad Octal"],
  [0xdc, "KP_DEC", "DEC", "Keypad Decimal"],
  [0xdd, "KP_HEX", "HEX", "Keypad Hexadecimal"],
];
for (const [code, id, label, name] of KP_EXT) k(code, id, label, name, "Keypad");
k(0xe0, "LCTRL", "LCTL", "Left Control", "Modifiers", { aliases: ["LEFT_CONTROL", "LCTL"] });
k(0xe1, "LSHFT", "LSFT", "Left Shift", "Modifiers", { aliases: ["LEFT_SHIFT", "LSHIFT"] });
k(0xe2, "LALT", "LALT", "Left Alt / Option", "Modifiers", { aliases: ["LEFT_ALT", "OPTION"] });
k(0xe3, "LGUI", "LGUI", "Left GUI / Cmd / Win", "Modifiers", { aliases: ["LEFT_GUI", "CMD", "WIN", "SUPER", "META"] });
k(0xe4, "RCTRL", "RCTL", "Right Control", "Modifiers", { aliases: ["RIGHT_CONTROL", "RCTL"] });
k(0xe5, "RSHFT", "RSFT", "Right Shift", "Modifiers", { aliases: ["RIGHT_SHIFT", "RSHIFT"] });
k(0xe6, "RALT", "RALT", "Right Alt / AltGr", "Modifiers", { aliases: ["RIGHT_ALT", "ALTGR"] });
k(0xe7, "RGUI", "RGUI", "Right GUI / Cmd / Win", "Modifiers", { aliases: ["RIGHT_GUI"] });
// Fill reserved usages so the full 0x00..=0xE7 range is addressable.
for (const range of [
  [0xa5, 0xaf],
  [0xde, 0xdf],
]) {
  for (let c = range[0]!; c <= range[1]!; c++) {
    const hex = c.toString(16).toUpperCase().padStart(2, "0");
    k(c, `RESERVED_${hex}`, `x${hex}`, `Reserved 0x${hex}`, "Other");
  }
}

// ---- Consumer page 0x0C (0x8000 | usage) -----------------------------------
const C = (usage: number) => CONSUMER_FLAG | usage;
k(C(0xcd), "C_PLAY_PAUSE", "PLAY", "Play / Pause", "Media", { aliases: ["PP", "MEDIA"] });
k(C(0xb5), "C_NEXT", "NEXT", "Next track", "Media");
k(C(0xb6), "C_PREV", "PREV", "Previous track", "Media", { aliases: ["PREVIOUS"] });
k(C(0xb7), "C_STOP", "STOP", "Stop", "Media");
k(C(0xb3), "C_FF", "FF", "Fast forward", "Media");
k(C(0xb4), "C_RW", "RW", "Rewind", "Media");
k(C(0xb8), "C_EJECT", "EJCT", "Eject", "Media");
k(C(0xe2), "C_MUTE", "MUTE", "Mute", "Media");
k(C(0xe9), "C_VOL_UP", "VOL+", "Volume up", "Media", { aliases: ["VOLUME"] });
k(C(0xea), "C_VOL_DN", "VOL-", "Volume down", "Media", { aliases: ["VOLUME"] });
k(C(0x6f), "C_BRI_UP", "BRI+", "Brightness up", "Media", { aliases: ["BRIGHTNESS"] });
k(C(0x70), "C_BRI_DN", "BRI-", "Brightness down", "Media", { aliases: ["BRIGHTNESS"] });
k(C(0x30), "C_POWER", "POWR", "System power", "System");
k(C(0x32), "C_SLEEP", "SLP", "System sleep", "System");
k(C(0x183), "C_AL_MEDIA", "MDIA", "Media player", "Media");
k(C(0x18a), "C_AL_MAIL", "MAIL", "Mail", "System");
k(C(0x192), "C_AL_CALC", "CALC", "Calculator", "System");
k(C(0x194), "C_AL_FILES", "FILE", "File browser", "System");
k(C(0x19e), "C_AL_LOCK", "LOCK", "Lock screen", "System");
k(C(0x221), "C_AC_SEARCH", "SRCH", "Search", "System");
k(C(0x223), "C_AC_HOME", "WWW", "Browser home", "System");
k(C(0x224), "C_AC_BACK", "BACK", "Browser back", "System");
k(C(0x225), "C_AC_FORWARD", "FWD", "Browser forward", "System");
k(C(0x227), "C_AC_REFRESH", "RFSH", "Browser refresh", "System");
k(C(0x22a), "C_AC_BOOKMARKS", "BKMK", "Bookmarks", "System");
k(C(0x29f), "C_AC_DESKTOP", "DESK", "Show desktop", "System");
k(C(0xcf), "C_VOICE", "VOIC", "Voice command", "System");

export const KEYCODES: readonly KeyCodeInfo[] = T;

const BY_CODE = new Map<number, KeyCodeInfo>(T.map((e) => [e.code, e]));
const BY_ID = new Map<string, KeyCodeInfo>();
for (const e of T) {
  BY_ID.set(e.id, e);
  for (const a of e.aliases ?? []) if (!BY_ID.has(a)) BY_ID.set(a, e);
}

export const isConsumer = (code: number): boolean => (code & CONSUMER_FLAG) !== 0;

export function keyInfo(code: number): KeyCodeInfo | undefined {
  return BY_CODE.get(code);
}

/** Look up by ZMK id or alias, e.g. `keyByName("BACKSPACE")`. */
export function keyByName(name: string): KeyCodeInfo | undefined {
  return BY_ID.get(name.toUpperCase());
}

/** Resolve a ZMK-style key id to its code; throws for unknown names. */
export function kc(name: string): number {
  const info = keyByName(name);
  if (!info) throw new Error(`unknown keycode name ${name}`);
  return info.code;
}

export function keyLabel(code: number): string {
  const info = BY_CODE.get(code);
  if (info) return info.label;
  return isConsumer(code)
    ? `C${(code & 0x7fff).toString(16).toUpperCase().padStart(3, "0")}`
    : `x${code.toString(16).toUpperCase().padStart(2, "0")}`;
}

export function keyName(code: number): string {
  const info = BY_CODE.get(code);
  if (info) return info.name;
  return isConsumer(code)
    ? `Consumer usage 0x${(code & 0x7fff).toString(16).toUpperCase().padStart(3, "0")}`
    : `Keyboard usage 0x${code.toString(16).toUpperCase().padStart(2, "0")}`;
}

/** Case-insensitive search across label, id, name and aliases; best matches first. */
export function searchKeycodes(query: string, category?: KeyCategory | null): KeyCodeInfo[] {
  const q = query.trim().toLowerCase();
  const pool = category ? T.filter((e) => e.category === category) : T;
  if (!q) return pool.filter((e) => category || e.category !== "Other");
  const scored: [number, KeyCodeInfo][] = [];
  for (const e of pool) {
    const label = e.label.toLowerCase();
    const id = e.id.toLowerCase();
    const hex = `0x${e.code.toString(16).padStart(2, "0")}`;
    let score = -1;
    if (label === q || id === q || e.shifted === q) score = 100;
    else if (e.aliases?.some((a) => a.toLowerCase() === q)) score = 90;
    else if (hex === q) score = 85;
    else if (label.startsWith(q) || id.startsWith(q)) score = 70;
    else if (e.name.toLowerCase().includes(q)) score = 50;
    else if (id.includes(q) || e.aliases?.some((a) => a.toLowerCase().includes(q))) score = 40;
    if (score >= 0) scored.push([score, e]);
  }
  scored.sort((a, b) => b[0] - a[0] || a[1].code - b[1].code);
  return scored.map(([, e]) => e);
}

// ---- Modifiers -------------------------------------------------------------

export const MODIFIER_BITS = [
  { bit: 0x01, id: "LCTRL", short: "LC", glyph: "⌃", name: "Left Ctrl" },
  { bit: 0x02, id: "LSHFT", short: "LS", glyph: "⇧", name: "Left Shift" },
  { bit: 0x04, id: "LALT", short: "LA", glyph: "⌥", name: "Left Alt" },
  { bit: 0x08, id: "LGUI", short: "LG", glyph: "⌘", name: "Left GUI" },
  { bit: 0x10, id: "RCTRL", short: "RC", glyph: "⌃", name: "Right Ctrl" },
  { bit: 0x20, id: "RSHFT", short: "RS", glyph: "⇧", name: "Right Shift" },
  { bit: 0x40, id: "RALT", short: "RA", glyph: "⌥", name: "Right Alt" },
  { bit: 0x80, id: "RGUI", short: "RG", glyph: "⌘", name: "Right GUI" },
] as const;

const SHIFT_ONLY = (mods: number) => mods === 0x02 || mods === 0x20 || mods === 0x22;

/** Compact keycap label for a key + modifier chord: `LS(N9)` renders as `(`. */
export function chordLabel(code: number, mods: number): string {
  if (mods === 0) return keyLabel(code);
  const info = BY_CODE.get(code);
  if (SHIFT_ONLY(mods) && info?.shifted) return info.shifted;
  const glyphs = MODIFIER_BITS.filter((m) => mods & m.bit)
    .map((m) => m.glyph)
    .filter((g, i, a) => a.indexOf(g) === i)
    .join("");
  return `${glyphs}${keyLabel(code)}`;
}

/** ZMK-style expression, e.g. `LS(N9)` or `LC(LS(T))`. */
export function chordExpression(code: number, mods: number): string {
  const base = BY_CODE.get(code)?.id ?? `0x${code.toString(16)}`;
  return MODIFIER_BITS.filter((m) => mods & m.bit)
    .reverse()
    .reduce((inner, m) => `${m.short}(${inner})`, base);
}
