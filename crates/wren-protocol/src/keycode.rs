//! [`KeyCode`]: a `u16` covering the USB HID Keyboard page and, with bit 15
//! set, the Consumer page.

use serde::{Deserialize, Serialize};

use crate::modifiers::Modifiers;

/// A key code as stored in keymaps and sent on the wire.
///
/// - `0x0000..=0x00E7`: USB HID Usage Page `0x07` (Keyboard/Keypad) usage IDs.
///   `0x0000` means "no key".
/// - `0x8000 | usage`: USB HID Usage Page `0x0C` (Consumer) usage IDs, for
///   example `0x80CD` for Play/Pause.
///
/// Every other value is reserved; see [`KeyCode::is_valid`].
///
/// On the wire this is a bare `postcard` `u16` varint.
#[derive(
    Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default,
)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[serde(transparent)]
pub struct KeyCode(pub u16);

/// Declares `KeyCode` associated constants from `NAME = value, "doc";` rows.
macro_rules! key_codes {
    ($( $name:ident = $value:expr, $doc:literal; )*) => {
        impl KeyCode {
            $(
                #[doc = $doc]
                pub const $name: KeyCode = KeyCode($value);
            )*
        }
    };
}

impl KeyCode {
    /// Bit that marks a Consumer page usage.
    pub const CONSUMER_FLAG: u16 = 0x8000;

    /// Mask of the Consumer usage ID bits.
    pub const CONSUMER_USAGE_MASK: u16 = 0x7FFF;

    /// Highest Keyboard page usage ID (Right GUI).
    pub const KEYBOARD_USAGE_MAX: u16 = 0x00E7;

    /// Builds a Keyboard page key code from its HID usage ID.
    pub const fn keyboard(usage: u8) -> Self {
        Self(usage as u16)
    }

    /// Builds a Consumer page key code from its HID usage ID.
    ///
    /// Consumer usage IDs fit in 15 bits; bit 15 of `usage` is ignored.
    pub const fn consumer(usage: u16) -> Self {
        Self(Self::CONSUMER_FLAG | (usage & Self::CONSUMER_USAGE_MASK))
    }

    /// The raw wire value.
    pub const fn raw(&self) -> u16 {
        self.0
    }

    /// `true` for [`KeyCode::NONE`] (`0x0000`), which presses nothing.
    pub const fn is_none(&self) -> bool {
        self.0 == 0
    }

    /// `true` if this is a Consumer page usage (bit 15 set).
    pub const fn is_consumer(&self) -> bool {
        self.0 & Self::CONSUMER_FLAG != 0
    }

    /// `true` if this is a Keyboard page usage that presses something
    /// (`0x0001..=0x00E7`), including the modifier keys.
    pub const fn is_keyboard(&self) -> bool {
        self.0 >= 1 && self.0 <= Self::KEYBOARD_USAGE_MAX
    }

    /// `true` for the eight modifier keys (`0x00E0..=0x00E7`).
    pub const fn is_modifier(&self) -> bool {
        self.0 >= Self::LCTRL.0 && self.0 <= Self::RGUI.0
    }

    /// `true` unless the value is in the reserved range `0x00E8..=0x7FFF`.
    pub const fn is_valid(&self) -> bool {
        self.0 <= Self::KEYBOARD_USAGE_MAX || self.is_consumer()
    }

    /// The Consumer page usage ID, or `None` for Keyboard page codes.
    pub const fn consumer_usage(&self) -> Option<u16> {
        if self.is_consumer() {
            Some(self.0 & Self::CONSUMER_USAGE_MASK)
        } else {
            None
        }
    }

    /// The Keyboard page usage ID to place in a keyboard HID report.
    ///
    /// Returns `None` for [`KeyCode::NONE`], Consumer page codes and reserved
    /// values, so a caller can add the result to a report unconditionally.
    /// Modifier keys return their usage ID (`0xE0..=0xE7`); use
    /// [`KeyCode::modifier_mask`] to get their report bit instead.
    pub const fn hid_usage(&self) -> Option<u8> {
        if self.is_keyboard() {
            Some(self.0 as u8)
        } else {
            None
        }
    }

    /// The modifier bit for a modifier key code, or `None` for any other code.
    pub const fn modifier_mask(&self) -> Option<Modifiers> {
        if self.is_modifier() {
            Some(Modifiers(1 << (self.0 - Self::LCTRL.0)))
        } else {
            None
        }
    }
}

impl From<u16> for KeyCode {
    fn from(raw: u16) -> Self {
        Self(raw)
    }
}

impl From<KeyCode> for u16 {
    fn from(code: KeyCode) -> Self {
        code.0
    }
}

// USB HID Usage Tables, Keyboard/Keypad page (0x07).
key_codes! {
    NONE = 0x0000, "No key.";

    A = 0x0004, "`a` and `A`.";
    B = 0x0005, "`b` and `B`.";
    C = 0x0006, "`c` and `C`.";
    D = 0x0007, "`d` and `D`.";
    E = 0x0008, "`e` and `E`.";
    F = 0x0009, "`f` and `F`.";
    G = 0x000A, "`g` and `G`.";
    H = 0x000B, "`h` and `H`.";
    I = 0x000C, "`i` and `I`.";
    J = 0x000D, "`j` and `J`.";
    K = 0x000E, "`k` and `K`.";
    L = 0x000F, "`l` and `L`.";
    M = 0x0010, "`m` and `M`.";
    N = 0x0011, "`n` and `N`.";
    O = 0x0012, "`o` and `O`.";
    P = 0x0013, "`p` and `P`.";
    Q = 0x0014, "`q` and `Q`.";
    R = 0x0015, "`r` and `R`.";
    S = 0x0016, "`s` and `S`.";
    T = 0x0017, "`t` and `T`.";
    U = 0x0018, "`u` and `U`.";
    V = 0x0019, "`v` and `V`.";
    W = 0x001A, "`w` and `W`.";
    X = 0x001B, "`x` and `X`.";
    Y = 0x001C, "`y` and `Y`.";
    Z = 0x001D, "`z` and `Z`.";

    N1 = 0x001E, "`1` and `!`.";
    N2 = 0x001F, "`2` and `@`.";
    N3 = 0x0020, "`3` and `#`.";
    N4 = 0x0021, "`4` and `$`.";
    N5 = 0x0022, "`5` and `%`.";
    N6 = 0x0023, "`6` and `^`.";
    N7 = 0x0024, "`7` and `&`.";
    N8 = 0x0025, "`8` and `*`.";
    N9 = 0x0026, "`9` and `(`.";
    N0 = 0x0027, "`0` and `)`.";

    ENTER = 0x0028, "Return (Enter).";
    RET = 0x0028, "Alias of [`KeyCode::ENTER`].";
    ESC = 0x0029, "Escape.";
    ESCAPE = 0x0029, "Alias of [`KeyCode::ESC`].";
    BACKSPACE = 0x002A, "Backspace.";
    BSPC = 0x002A, "Alias of [`KeyCode::BACKSPACE`].";
    TAB = 0x002B, "Tab.";
    SPACE = 0x002C, "Spacebar.";
    MINUS = 0x002D, "`-` and `_`.";
    EQUAL = 0x002E, "`=` and `+`.";
    LEFT_BRACKET = 0x002F, "`[` and `{`.";
    LBKT = 0x002F, "Alias of [`KeyCode::LEFT_BRACKET`].";
    RIGHT_BRACKET = 0x0030, "`]` and `}`.";
    RBKT = 0x0030, "Alias of [`KeyCode::RIGHT_BRACKET`].";
    BACKSLASH = 0x0031, "`\\` and `|`.";
    BSLH = 0x0031, "Alias of [`KeyCode::BACKSLASH`].";
    NON_US_HASH = 0x0032, "Non-US `#` and `~`.";
    SEMI = 0x0033, "`;` and `:`.";
    SEMICOLON = 0x0033, "Alias of [`KeyCode::SEMI`].";
    SINGLE_QUOTE = 0x0034, "`'` and `\"`.";
    SQT = 0x0034, "Alias of [`KeyCode::SINGLE_QUOTE`].";
    GRAVE = 0x0035, "`` ` `` and `~`.";
    COMMA = 0x0036, "`,` and `<`.";
    DOT = 0x0037, "`.` and `>`.";
    PERIOD = 0x0037, "Alias of [`KeyCode::DOT`].";
    FSLH = 0x0038, "`/` and `?`.";
    SLASH = 0x0038, "Alias of [`KeyCode::FSLH`].";
    CAPS_LOCK = 0x0039, "Caps Lock.";
    CAPS = 0x0039, "Alias of [`KeyCode::CAPS_LOCK`].";

    F1 = 0x003A, "F1.";
    F2 = 0x003B, "F2.";
    F3 = 0x003C, "F3.";
    F4 = 0x003D, "F4.";
    F5 = 0x003E, "F5.";
    F6 = 0x003F, "F6.";
    F7 = 0x0040, "F7.";
    F8 = 0x0041, "F8.";
    F9 = 0x0042, "F9.";
    F10 = 0x0043, "F10.";
    F11 = 0x0044, "F11.";
    F12 = 0x0045, "F12.";

    PRINT_SCREEN = 0x0046, "Print Screen.";
    PSCRN = 0x0046, "Alias of [`KeyCode::PRINT_SCREEN`].";
    SCROLL_LOCK = 0x0047, "Scroll Lock.";
    PAUSE_BREAK = 0x0048, "Pause / Break.";
    INSERT = 0x0049, "Insert.";
    INS = 0x0049, "Alias of [`KeyCode::INSERT`].";
    HOME = 0x004A, "Home.";
    PAGE_UP = 0x004B, "Page Up.";
    PG_UP = 0x004B, "Alias of [`KeyCode::PAGE_UP`].";
    DELETE = 0x004C, "Delete Forward.";
    DEL = 0x004C, "Alias of [`KeyCode::DELETE`].";
    END = 0x004D, "End.";
    PAGE_DOWN = 0x004E, "Page Down.";
    PG_DN = 0x004E, "Alias of [`KeyCode::PAGE_DOWN`].";
    RIGHT = 0x004F, "Right Arrow.";
    LEFT = 0x0050, "Left Arrow.";
    DOWN = 0x0051, "Down Arrow.";
    UP = 0x0052, "Up Arrow.";

    NUM_LOCK = 0x0053, "Keypad Num Lock and Clear.";
    KP_SLASH = 0x0054, "Keypad `/`.";
    KP_ASTERISK = 0x0055, "Keypad `*`.";
    KP_MINUS = 0x0056, "Keypad `-`.";
    KP_PLUS = 0x0057, "Keypad `+`.";
    KP_ENTER = 0x0058, "Keypad Enter.";
    KP_N1 = 0x0059, "Keypad `1` and End.";
    KP_N2 = 0x005A, "Keypad `2` and Down Arrow.";
    KP_N3 = 0x005B, "Keypad `3` and Page Down.";
    KP_N4 = 0x005C, "Keypad `4` and Left Arrow.";
    KP_N5 = 0x005D, "Keypad `5`.";
    KP_N6 = 0x005E, "Keypad `6` and Right Arrow.";
    KP_N7 = 0x005F, "Keypad `7` and Home.";
    KP_N8 = 0x0060, "Keypad `8` and Up Arrow.";
    KP_N9 = 0x0061, "Keypad `9` and Page Up.";
    KP_N0 = 0x0062, "Keypad `0` and Insert.";
    KP_DOT = 0x0063, "Keypad `.` and Delete.";
    NON_US_BACKSLASH = 0x0064, "Non-US `\\` and `|`.";
    APPLICATION = 0x0065, "Application (context menu).";
    K_APP = 0x0065, "Alias of [`KeyCode::APPLICATION`].";
    POWER = 0x0066, "Keyboard Power.";
    KP_EQUAL = 0x0067, "Keypad `=`.";

    F13 = 0x0068, "F13.";
    F14 = 0x0069, "F14.";
    F15 = 0x006A, "F15.";
    F16 = 0x006B, "F16.";
    F17 = 0x006C, "F17.";
    F18 = 0x006D, "F18.";
    F19 = 0x006E, "F19.";
    F20 = 0x006F, "F20.";
    F21 = 0x0070, "F21.";
    F22 = 0x0071, "F22.";
    F23 = 0x0072, "F23.";
    F24 = 0x0073, "F24.";

    EXECUTE = 0x0074, "Execute.";
    HELP = 0x0075, "Help.";
    MENU = 0x0076, "Menu.";
    SELECT = 0x0077, "Select.";
    STOP = 0x0078, "Stop.";
    AGAIN = 0x0079, "Again (redo).";
    UNDO = 0x007A, "Undo.";
    CUT = 0x007B, "Cut.";
    COPY = 0x007C, "Copy.";
    PASTE = 0x007D, "Paste.";
    FIND = 0x007E, "Find.";
    MUTE = 0x007F, "Keyboard Mute. Most hosts expect [`KeyCode::C_MUTE`] instead.";
    VOLUME_UP = 0x0080, "Keyboard Volume Up. Most hosts expect [`KeyCode::C_VOL_UP`] instead.";
    VOLUME_DOWN = 0x0081, "Keyboard Volume Down. Most hosts expect [`KeyCode::C_VOL_DN`] instead.";
    LOCKING_CAPS = 0x0082, "Locking Caps Lock.";
    LOCKING_NUM = 0x0083, "Locking Num Lock.";
    LOCKING_SCROLL = 0x0084, "Locking Scroll Lock.";
    KP_COMMA = 0x0085, "Keypad `,`.";
    KP_EQUAL_AS400 = 0x0086, "Keypad `=` on AS/400 keyboards.";

    INT1 = 0x0087, "International 1 (Ro).";
    INT2 = 0x0088, "International 2 (Katakana/Hiragana).";
    INT3 = 0x0089, "International 3 (Yen).";
    INT4 = 0x008A, "International 4 (Henkan).";
    INT5 = 0x008B, "International 5 (Muhenkan).";
    INT6 = 0x008C, "International 6 (Keypad comma, PC9800).";
    INT7 = 0x008D, "International 7.";
    INT8 = 0x008E, "International 8.";
    INT9 = 0x008F, "International 9.";
    LANG1 = 0x0090, "Language 1 (Hangul/English).";
    LANG2 = 0x0091, "Language 2 (Hanja).";
    LANG3 = 0x0092, "Language 3 (Katakana).";
    LANG4 = 0x0093, "Language 4 (Hiragana).";
    LANG5 = 0x0094, "Language 5 (Zenkaku/Hankaku).";
    LANG6 = 0x0095, "Language 6.";
    LANG7 = 0x0096, "Language 7.";
    LANG8 = 0x0097, "Language 8.";
    LANG9 = 0x0098, "Language 9.";

    ALT_ERASE = 0x0099, "Alternate Erase.";
    SYSREQ = 0x009A, "SysReq / Attention.";
    CANCEL = 0x009B, "Cancel.";
    CLEAR = 0x009C, "Clear.";
    PRIOR = 0x009D, "Prior.";
    RETURN2 = 0x009E, "Return (distinct from [`KeyCode::ENTER`]).";
    SEPARATOR = 0x009F, "Separator.";
    OUT = 0x00A0, "Out.";
    OPER = 0x00A1, "Oper.";
    CLEAR_AGAIN = 0x00A2, "Clear / Again.";
    CRSEL = 0x00A3, "CrSel / Props.";
    EXSEL = 0x00A4, "ExSel.";

    LCTRL = 0x00E0, "Left Control.";
    LSHIFT = 0x00E1, "Left Shift.";
    LALT = 0x00E2, "Left Alt.";
    LGUI = 0x00E3, "Left GUI (Windows / Command / Super).";
    RCTRL = 0x00E4, "Right Control.";
    RSHIFT = 0x00E5, "Right Shift.";
    RALT = 0x00E6, "Right Alt (AltGr).";
    RGUI = 0x00E7, "Right GUI (Windows / Command / Super).";
}

// USB HID Usage Tables, Consumer page (0x0C), encoded as `0x8000 | usage`.
key_codes! {
    C_POWER = 0x8030, "Consumer Power.";
    C_SLEEP = 0x8032, "Consumer Sleep.";
    C_MENU = 0x8040, "Consumer Menu.";
    C_BRI_UP = 0x806F, "Display Brightness Increment.";
    C_BRI_DN = 0x8070, "Display Brightness Decrement.";
    C_PLAY = 0x80B0, "Play.";
    C_PAUSE = 0x80B1, "Pause.";
    C_RECORD = 0x80B2, "Record.";
    C_FAST_FORWARD = 0x80B3, "Fast Forward.";
    C_FF = 0x80B3, "Alias of [`KeyCode::C_FAST_FORWARD`].";
    C_REWIND = 0x80B4, "Rewind.";
    C_RW = 0x80B4, "Alias of [`KeyCode::C_REWIND`].";
    C_NEXT = 0x80B5, "Scan Next Track.";
    C_PREV = 0x80B6, "Scan Previous Track.";
    C_STOP = 0x80B7, "Stop.";
    C_EJECT = 0x80B8, "Eject.";
    C_PLAY_PAUSE = 0x80CD, "Play/Pause.";
    C_PP = 0x80CD, "Alias of [`KeyCode::C_PLAY_PAUSE`].";
    C_MUTE = 0x80E2, "Mute.";
    C_VOL_UP = 0x80E9, "Volume Increment.";
    C_VOL_DN = 0x80EA, "Volume Decrement.";
    C_AL_MEDIA_SELECT = 0x8183, "AL Consumer Control Configuration (media player).";
    C_AL_EMAIL = 0x818A, "AL Email Reader.";
    C_AL_CALC = 0x8192, "AL Calculator.";
    C_AL_FILES = 0x8194, "AL Local Machine Browser (file manager).";
    C_AL_WWW = 0x8196, "AL Internet Browser.";
    C_AL_LOCK = 0x819E, "AL Terminal Lock / Screensaver.";
    C_AC_SEARCH = 0x8221, "AC Search.";
    C_AC_HOME = 0x8223, "AC Home.";
    C_AC_BACK = 0x8224, "AC Back.";
    C_AC_FORWARD = 0x8225, "AC Forward.";
    C_AC_STOP = 0x8226, "AC Stop.";
    C_AC_REFRESH = 0x8227, "AC Refresh.";
    C_AC_BOOKMARKS = 0x822A, "AC Bookmarks.";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_page_values_match_hid_usage_tables() {
        assert_eq!(KeyCode::NONE.0, 0x00);
        assert_eq!(KeyCode::A.0, 0x04);
        assert_eq!(KeyCode::Z.0, 0x1D);
        assert_eq!(KeyCode::N1.0, 0x1E);
        assert_eq!(KeyCode::N9.0, 0x26);
        assert_eq!(KeyCode::N0.0, 0x27);
        assert_eq!(KeyCode::ENTER.0, 0x28);
        assert_eq!(KeyCode::ESC.0, 0x29);
        assert_eq!(KeyCode::BACKSPACE.0, 0x2A);
        assert_eq!(KeyCode::TAB.0, 0x2B);
        assert_eq!(KeyCode::SPACE.0, 0x2C);
        assert_eq!(KeyCode::MINUS.0, 0x2D);
        assert_eq!(KeyCode::EQUAL.0, 0x2E);
        assert_eq!(KeyCode::LEFT_BRACKET.0, 0x2F);
        assert_eq!(KeyCode::RIGHT_BRACKET.0, 0x30);
        assert_eq!(KeyCode::BACKSLASH.0, 0x31);
        assert_eq!(KeyCode::SEMI.0, 0x33);
        assert_eq!(KeyCode::SINGLE_QUOTE.0, 0x34);
        assert_eq!(KeyCode::GRAVE.0, 0x35);
        assert_eq!(KeyCode::COMMA.0, 0x36);
        assert_eq!(KeyCode::DOT.0, 0x37);
        assert_eq!(KeyCode::FSLH.0, 0x38);
        assert_eq!(KeyCode::CAPS_LOCK.0, 0x39);
        assert_eq!(KeyCode::F1.0, 0x3A);
        assert_eq!(KeyCode::F12.0, 0x45);
        assert_eq!(KeyCode::DELETE.0, 0x4C);
        assert_eq!(KeyCode::RIGHT.0, 0x4F);
        assert_eq!(KeyCode::LEFT.0, 0x50);
        assert_eq!(KeyCode::DOWN.0, 0x51);
        assert_eq!(KeyCode::UP.0, 0x52);
        assert_eq!(KeyCode::F13.0, 0x68);
        assert_eq!(KeyCode::F24.0, 0x73);
        assert_eq!(KeyCode::LCTRL.0, 0xE0);
        assert_eq!(KeyCode::LSHIFT.0, 0xE1);
        assert_eq!(KeyCode::LALT.0, 0xE2);
        assert_eq!(KeyCode::LGUI.0, 0xE3);
        assert_eq!(KeyCode::RCTRL.0, 0xE4);
        assert_eq!(KeyCode::RSHIFT.0, 0xE5);
        assert_eq!(KeyCode::RALT.0, 0xE6);
        assert_eq!(KeyCode::RGUI.0, 0xE7);
    }

    #[test]
    fn letters_digits_and_function_keys_are_contiguous() {
        let letters = [
            KeyCode::A,
            KeyCode::B,
            KeyCode::C,
            KeyCode::D,
            KeyCode::E,
            KeyCode::F,
            KeyCode::G,
            KeyCode::H,
            KeyCode::I,
            KeyCode::J,
            KeyCode::K,
            KeyCode::L,
            KeyCode::M,
            KeyCode::N,
            KeyCode::O,
            KeyCode::P,
            KeyCode::Q,
            KeyCode::R,
            KeyCode::S,
            KeyCode::T,
            KeyCode::U,
            KeyCode::V,
            KeyCode::W,
            KeyCode::X,
            KeyCode::Y,
            KeyCode::Z,
        ];
        for (offset, code) in letters.iter().enumerate() {
            assert_eq!(code.0, 0x04 + offset as u16);
        }
        let digits = [
            KeyCode::N1,
            KeyCode::N2,
            KeyCode::N3,
            KeyCode::N4,
            KeyCode::N5,
            KeyCode::N6,
            KeyCode::N7,
            KeyCode::N8,
            KeyCode::N9,
            KeyCode::N0,
        ];
        for (offset, code) in digits.iter().enumerate() {
            assert_eq!(code.0, 0x1E + offset as u16);
        }
        let function_keys = [
            KeyCode::F1,
            KeyCode::F2,
            KeyCode::F3,
            KeyCode::F4,
            KeyCode::F5,
            KeyCode::F6,
            KeyCode::F7,
            KeyCode::F8,
            KeyCode::F9,
            KeyCode::F10,
            KeyCode::F11,
            KeyCode::F12,
        ];
        for (offset, code) in function_keys.iter().enumerate() {
            assert_eq!(code.0, 0x3A + offset as u16);
        }
    }

    #[test]
    fn consumer_page_values_match_protocol_doc() {
        assert_eq!(KeyCode::C_PLAY_PAUSE.0, 0x80CD);
        assert_eq!(KeyCode::C_VOL_UP.0, 0x80E9);
        assert_eq!(KeyCode::C_VOL_DN.0, 0x80EA);
        assert_eq!(KeyCode::C_MUTE.0, 0x80E2);
        assert_eq!(KeyCode::C_NEXT.0, 0x80B5);
        assert_eq!(KeyCode::C_PREV.0, 0x80B6);
        assert_eq!(KeyCode::C_AL_CALC.0, 0x8192);
        assert_eq!(KeyCode::consumer(0x00CD), KeyCode::C_PLAY_PAUSE);
        assert_eq!(KeyCode::consumer(0x80CD), KeyCode::C_PLAY_PAUSE);
    }

    #[test]
    fn classification_helpers() {
        assert!(KeyCode::NONE.is_none());
        assert!(KeyCode::NONE.is_valid());
        assert!(!KeyCode::NONE.is_keyboard());
        assert_eq!(KeyCode::NONE.hid_usage(), None);
        assert_eq!(KeyCode::NONE.consumer_usage(), None);

        assert!(KeyCode::A.is_keyboard());
        assert!(!KeyCode::A.is_consumer());
        assert!(!KeyCode::A.is_modifier());
        assert_eq!(KeyCode::A.hid_usage(), Some(0x04));
        assert_eq!(KeyCode::A.consumer_usage(), None);
        assert_eq!(KeyCode::keyboard(0x04), KeyCode::A);

        assert!(KeyCode::RGUI.is_keyboard());
        assert!(KeyCode::RGUI.is_modifier());
        assert_eq!(KeyCode::RGUI.hid_usage(), Some(0xE7));

        assert!(KeyCode::C_VOL_UP.is_consumer());
        assert!(KeyCode::C_VOL_UP.is_valid());
        assert!(!KeyCode::C_VOL_UP.is_keyboard());
        assert_eq!(KeyCode::C_VOL_UP.hid_usage(), None);
        assert_eq!(KeyCode::C_VOL_UP.consumer_usage(), Some(0x00E9));
        assert_eq!(KeyCode::C_AC_HOME.consumer_usage(), Some(0x0223));

        for reserved in [KeyCode(0x00E8), KeyCode(0x0100), KeyCode(0x7FFF)] {
            assert!(!reserved.is_valid());
            assert!(!reserved.is_keyboard());
            assert!(!reserved.is_consumer());
            assert_eq!(reserved.hid_usage(), None);
            assert_eq!(reserved.consumer_usage(), None);
        }
    }

    #[test]
    fn modifier_keys_map_to_modifier_bits() {
        assert_eq!(KeyCode::LCTRL.modifier_mask(), Some(Modifiers::LCTRL));
        assert_eq!(KeyCode::LSHIFT.modifier_mask(), Some(Modifiers::LSHIFT));
        assert_eq!(KeyCode::LALT.modifier_mask(), Some(Modifiers::LALT));
        assert_eq!(KeyCode::LGUI.modifier_mask(), Some(Modifiers::LGUI));
        assert_eq!(KeyCode::RCTRL.modifier_mask(), Some(Modifiers::RCTRL));
        assert_eq!(KeyCode::RSHIFT.modifier_mask(), Some(Modifiers::RSHIFT));
        assert_eq!(KeyCode::RALT.modifier_mask(), Some(Modifiers::RALT));
        assert_eq!(KeyCode::RGUI.modifier_mask(), Some(Modifiers::RGUI));
        assert_eq!(KeyCode::A.modifier_mask(), None);
        assert_eq!(KeyCode::C_MUTE.modifier_mask(), None);
    }

    #[test]
    fn conversions_preserve_the_raw_value() {
        assert_eq!(KeyCode::from(0x80CD), KeyCode::C_PLAY_PAUSE);
        assert_eq!(u16::from(KeyCode::C_PLAY_PAUSE), 0x80CD);
        assert_eq!(KeyCode::C_PLAY_PAUSE.raw(), 0x80CD);
        assert_eq!(KeyCode::default(), KeyCode::NONE);
    }
}
