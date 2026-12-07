//! Keymap behaviors: [`Action`], hold-tap profiles and combos.
//!
//! Field order and variant order are the wire format. See the crate-level
//! documentation before changing either.

use serde::{Deserialize, Serialize};

use crate::constants::MAX_COMBO_KEYS;
use crate::keycode::KeyCode;
use crate::modifiers::Modifiers;

/// What a key position does on a layer.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Action {
    /// `0`: does nothing.
    #[default]
    NoOp,
    /// `1`: falls through to the next lower active layer.
    Transparent,
    /// `2`: a key with an optional modifier chord, for example `LS(N9)` for `(`.
    Key {
        /// Key to send.
        code: KeyCode,
        /// Modifiers held while `code` is sent.
        mods: Modifiers,
    },
    /// `3`: activates a layer while held (`&mo`).
    MomentaryLayer(u8),
    /// `4`: toggles a layer on press (`&tog`).
    ToggleLayer(u8),
    /// `5`: one key when held, another when tapped, resolved by the
    /// [`HoldTapProfile`] with id `profile_id`.
    HoldTap {
        /// Id of the [`HoldTapProfile`] that decides hold versus tap.
        profile_id: u8,
        /// Key sent when the press resolves as a hold.
        hold_code: KeyCode,
        /// Modifiers sent with `hold_code`.
        hold_mods: Modifiers,
        /// Key sent when the press resolves as a tap.
        tap_code: KeyCode,
        /// Modifiers sent with `tap_code`.
        tap_mods: Modifiers,
    },
    /// `6`: momentary layer when held, key when tapped.
    LayerTap {
        /// Id of the [`HoldTapProfile`] that decides hold versus tap.
        profile_id: u8,
        /// Layer active while the key is held.
        layer: u8,
        /// Key sent when the press resolves as a tap.
        tap_code: KeyCode,
        /// Modifiers sent with `tap_code`.
        tap_mods: Modifiers,
    },
    /// `7`: switches the active BLE host profile (`0..4`).
    BtSelect(u8),
    /// `8`: clears the bond of the currently selected BLE host profile.
    BtClear,
    /// `9`: toggles the USB versus BLE host output preference.
    OutputToggle,
    /// `10`: reboots into the Adafruit UF2 bootloader
    /// ([`BOOTLOADER_GPREGRET_MAGIC`](crate::constants::BOOTLOADER_GPREGRET_MAGIC)).
    Bootloader,
    /// `11`: triggers an immediate coordinated deep sleep.
    SleepNow,
}

impl Action {
    /// Largest `postcard` encoding of an `Action`, in bytes
    /// ([`Action::HoldTap`] with two 3-byte key codes).
    pub const MAX_ENCODED_LEN: usize = 10;

    /// A plain key with no modifiers.
    pub const fn key(code: KeyCode) -> Self {
        Self::Key {
            code,
            mods: Modifiers::NONE,
        }
    }

    /// A key sent together with `mods`, for example `LS(N9)`.
    pub const fn key_with_mods(code: KeyCode, mods: Modifiers) -> Self {
        Self::Key { code, mods }
    }

    /// A hold-tap with no extra modifiers on either side.
    pub const fn hold_tap(profile_id: u8, hold_code: KeyCode, tap_code: KeyCode) -> Self {
        Self::HoldTap {
            profile_id,
            hold_code,
            hold_mods: Modifiers::NONE,
            tap_code,
            tap_mods: Modifiers::NONE,
        }
    }

    /// A layer-tap with no extra modifiers on the tap key.
    pub const fn layer_tap(profile_id: u8, layer: u8, tap_code: KeyCode) -> Self {
        Self::LayerTap {
            profile_id,
            layer,
            tap_code,
            tap_mods: Modifiers::NONE,
        }
    }
}

/// How a hold-tap decides between hold and tap when another key is pressed
/// before the tapping term elapses.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum HoldTapFlavor {
    /// `0`: hold as soon as another key is pressed.
    HoldPreferred,
    /// `1`: hold when another key is pressed and released.
    Balanced,
    /// `2`: hold only once the tapping term elapses.
    TapPreferred,
}

/// Named, runtime-editable timing and bilateral rules shared by every
/// [`Action::HoldTap`] and [`Action::LayerTap`] that references `id`.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct HoldTapProfile {
    /// Profile slot, `0..MAX_HOLD_TAP_PROFILES`.
    pub id: u8,
    /// Hold versus tap resolution strategy.
    pub flavor: HoldTapFlavor,
    /// How long a key must be held to resolve as a hold, in milliseconds.
    pub tapping_term_ms: u16,
    /// A press within this window after a tap of the same key repeats the tap
    /// instead of starting a hold, in milliseconds.
    pub quick_tap_ms: u16,
    /// A press within this window after any other key press resolves as a tap
    /// immediately, in milliseconds.
    pub require_prior_idle_ms: u16,
    /// Evaluate `hold_trigger_mask` on key release instead of key press.
    pub hold_trigger_on_release: bool,
    /// Bit `i` set: key position `i` triggers early hold resolution.
    pub hold_trigger_mask: u64,
}

/// Trigger key positions of a combo.
pub type ComboKeys = heapless::Vec<u8, MAX_COMBO_KEYS>;

/// A combo: an action triggered by pressing several keys together.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ComboDef {
    /// Combo slot, `0..MAX_COMBOS`.
    pub id: u8,
    /// Disabled combos are stored but never trigger.
    pub enabled: bool,
    /// Bit `L` set: the combo is active when layer `L` is the highest active
    /// layer. [`ComboDef::ALL_LAYERS`] enables it everywhere.
    pub layer_mask: u8,
    /// All trigger keys must be pressed within this window, in milliseconds.
    pub timeout_ms: u16,
    /// 2 to 4 trigger key positions.
    pub keys: ComboKeys,
    /// Action performed when the combo triggers.
    pub action: Action,
}

impl ComboDef {
    /// `layer_mask` value that enables a combo on every layer.
    pub const ALL_LAYERS: u8 = 0xFF;

    /// Fewest trigger keys a usable combo has.
    pub const MIN_KEYS: usize = 2;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructors_fill_in_empty_modifiers() {
        assert_eq!(
            Action::key(KeyCode::A),
            Action::Key {
                code: KeyCode::A,
                mods: Modifiers::NONE
            }
        );
        assert_eq!(
            Action::key_with_mods(KeyCode::N9, Modifiers::LSHIFT),
            Action::Key {
                code: KeyCode::N9,
                mods: Modifiers::LSHIFT
            }
        );
        assert_eq!(
            Action::hold_tap(1, KeyCode::LGUI, KeyCode::A),
            Action::HoldTap {
                profile_id: 1,
                hold_code: KeyCode::LGUI,
                hold_mods: Modifiers::NONE,
                tap_code: KeyCode::A,
                tap_mods: Modifiers::NONE
            }
        );
        assert_eq!(
            Action::layer_tap(0, 2, KeyCode::SPACE),
            Action::LayerTap {
                profile_id: 0,
                layer: 2,
                tap_code: KeyCode::SPACE,
                tap_mods: Modifiers::NONE
            }
        );
        assert_eq!(Action::default(), Action::NoOp);
    }

    #[test]
    fn max_encoded_len_is_the_worst_case_hold_tap() {
        let worst = Action::HoldTap {
            profile_id: u8::MAX,
            hold_code: KeyCode(u16::MAX),
            hold_mods: Modifiers::ALL,
            tap_code: KeyCode(u16::MAX),
            tap_mods: Modifiers::ALL,
        };
        let mut buf = [0u8; 16];
        let encoded = postcard::to_slice(&worst, &mut buf).unwrap();
        assert_eq!(encoded.len(), Action::MAX_ENCODED_LEN);
    }
}
