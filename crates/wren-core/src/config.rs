//! [`DynamicConfig`]: everything the configurator can change at runtime.
//!
//! The config lives in RAM, is edited through the validating `set_*` methods
//! (used by [`rpc_handler`](crate::rpc_handler)) and is persisted to flash as
//! one `postcard` blob with [`DynamicConfig::encode`] and
//! [`DynamicConfig::decode`].
//!
//! # Flash encoding
//!
//! Fields are encoded in declaration order. `layers` is the only field with a
//! custom encoding: each of the [`MAX_LAYERS`] layers is written as a
//! length-prefixed list with its trailing [`Action::NoOp`] entries trimmed,
//! so a 42-key board stores 42 actions per layer rather than
//! [`MAX_KEYS`]. The factory Corne config encodes to
//! [`DynamicConfig::CORNE_DEFAULT_ENCODED_LEN`] bytes, and no valid 42-key
//! config exceeds [`DynamicConfig::max_encoded_len`]`(42)` = 3,912 bytes, so
//! it always fits in one 4 KB page of the 32 KB storage partition.
//!
//! This blob is private to the firmware. It is not part of the wire protocol
//! in `docs/protocol.md`; [`DynamicConfig::version`] guards it against schema
//! changes instead.
//!
//! [`DynamicConfig::display`] is not in the blob: the firmware stores it
//! under its own flash key, so the touch screen can save its screen choice
//! without also saving unsaved keymap edits.

use core::fmt;

use serde::{Deserialize, Serialize};
use wren_protocol::{
    Action, CodecError, ComboDef, ComboKeys, DisplaySettings, DonglePower, HoldTapProfile,
    LayerKeys, MAX_BT_PROFILES, MAX_COMBO_KEYS, MAX_COMBOS, MAX_HOLD_TAP_PROFILES, MAX_KEYS,
    MAX_LAYERS, PROTOCOL_VERSION, PowerPolicy, RpcError,
};

use crate::corne::{
    self, BASE_LAYER, HML_PROFILE, HMR_PROFILE, NAV_LAYER, NUM_LAYER, SYSTEM_LAYER,
    TRANSPARENT_LAYER,
};

pub use crate::corne::{CorneMatrixMap, SplitHalf};

/// The actions of every layer, indexed `[layer][key position]`.
pub type Layers = [[Action; MAX_KEYS]; MAX_LAYERS];

/// TX power levels the nRF52840 radio supports, in dBm.
pub const ALLOWED_TX_POWER_DBM: [i8; 14] = [-40, -20, -16, -12, -8, -4, 0, 2, 3, 4, 5, 6, 7, 8];

/// Smallest BLE subrate factor a [`PowerPolicy`] may request.
pub const MIN_SUBRATE: u16 = 1;

/// Largest BLE subrate factor a [`PowerPolicy`] may request.
pub const MAX_SUBRATE: u16 = 500;

/// Longest accepted [`PowerPolicy::debounce_press_ms`].
pub const MAX_DEBOUNCE_PRESS_MS: u8 = 50;

/// Longest accepted [`PowerPolicy::debounce_release_ms`].
pub const MAX_DEBOUNCE_RELEASE_MS: u8 = 100;

/// Shortest accepted [`PowerPolicy::battery_report_interval_s`].
pub const MIN_BATTERY_REPORT_INTERVAL_S: u16 = 10;

/// [`ComboDef::timeout_ms`] of the factory (disabled) combo slots.
pub const DEFAULT_COMBO_TIMEOUT_MS: u16 = 50;

/// Why a stored config blob was rejected by [`DynamicConfig::decode`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ConfigError {
    /// The bytes are not a complete, well-formed config.
    Codec(CodecError),
    /// The blob was written with a different [`PROTOCOL_VERSION`].
    VersionMismatch {
        /// Version found in the blob.
        found: u16,
    },
    /// The blob decoded but holds a value the `set_*` methods would reject.
    Invalid(RpcError),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Codec(error) => write!(f, "stored config is malformed: {error}"),
            Self::VersionMismatch { found } => write!(
                f,
                "stored config has version {found}, expected {PROTOCOL_VERSION}"
            ),
            Self::Invalid(error) => write!(f, "stored config is invalid: {error}"),
        }
    }
}

impl core::error::Error for ConfigError {}

/// The runtime-editable keyboard configuration.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DynamicConfig {
    /// Schema version of this config; always [`PROTOCOL_VERSION`].
    pub version: u16,
    /// Key positions the board has (42 for Corne). Positions at or above
    /// `key_count` always hold [`Action::NoOp`].
    pub key_count: u8,
    /// Actions of every layer, indexed `[layer][key position]`.
    #[serde(with = "layers_serde")]
    pub layers: Layers,
    /// Hold-tap profiles; slot `i` always has `id == i`.
    pub hold_tap_profiles: [HoldTapProfile; MAX_HOLD_TAP_PROFILES],
    /// Combos; slot `i` always has `id == i`.
    pub combos: [ComboDef; MAX_COMBOS],
    /// Power management and debounce parameters.
    pub power_policy: PowerPolicy,
    /// Settings of the dongle's screen; see the module docs for how they
    /// are stored.
    #[serde(skip)]
    pub display: DisplaySettings,
    /// The dongle's own idle tiers, stored apart like the display settings.
    #[serde(skip)]
    pub dongle_power: DonglePower,
}

impl Default for DynamicConfig {
    /// The factory Corne config, [`DynamicConfig::corne_default`].
    fn default() -> Self {
        Self::corne_default()
    }
}

impl DynamicConfig {
    /// Upper bound on [`DynamicConfig::encode`] output for any config,
    /// including a full [`MAX_KEYS`]-key board with worst-case actions.
    pub const MAX_ENCODED_LEN: usize = Self::max_encoded_len(MAX_KEYS as u8);

    /// Exact [`DynamicConfig::encode`] output size of
    /// [`DynamicConfig::corne_default`], in bytes.
    pub const CORNE_DEFAULT_ENCODED_LEN: usize = 710;

    /// Upper bound on [`DynamicConfig::encode`] output for a board with
    /// `key_count` keys, in bytes.
    pub const fn max_encoded_len(key_count: u8) -> usize {
        // Worst-case postcard sizes: `u16` varint 3, `u32` varint 5, `u64`
        // varint 10, `u8` / `i8` / `bool` / small enum discriminant 1.
        const VERSION: usize = 3;
        const KEY_COUNT: usize = 1;
        const LAYER_LEN_PREFIX: usize = 1;
        const PROFILE: usize = 1 + 1 + 3 + 3 + 3 + 1 + 10;
        const COMBO: usize = 1 + 1 + 1 + 3 + (1 + MAX_COMBO_KEYS) + Action::MAX_ENCODED_LEN;
        const POLICY: usize = 5 + 5 + 5 + 3 + 3 + 1 + 1 + 3 + 1 + 1;

        let keys = if key_count as usize > MAX_KEYS {
            MAX_KEYS
        } else {
            key_count as usize
        };
        VERSION
            + KEY_COUNT
            + MAX_LAYERS * (LAYER_LEN_PREFIX + keys * Action::MAX_ENCODED_LEN)
            + MAX_HOLD_TAP_PROFILES * PROFILE
            + MAX_COMBOS * COMBO
            + POLICY
    }

    /// The factory Corne config:
    ///
    /// - Layer 0 (base), layer 1 (nav), layer 2 (num) and layer 3 (system);
    ///   layers 4 to 7 are transparent.
    /// - Profile 0 is `hml` and profile 1 is `hmr`, the bilateral home-row
    ///   mods on `F` (position 16) and `J` (position 19).
    /// - Every combo slot is disabled.
    /// - [`PowerPolicy::DEFAULT`].
    pub fn corne_default() -> Self {
        let mut config = Self {
            version: PROTOCOL_VERSION,
            key_count: CorneMatrixMap::KEY_COUNT,
            layers: [[Action::NoOp; MAX_KEYS]; MAX_LAYERS],
            hold_tap_profiles: [corne::unused_hold_tap_profile(0); MAX_HOLD_TAP_PROFILES],
            combos: core::array::from_fn(|_| unused_combo(0)),
            power_policy: PowerPolicy::DEFAULT,
            display: DisplaySettings::default(),
            dongle_power: DonglePower::DEFAULT,
        };
        config.reset_to_default();
        config
    }

    /// Turns `self` into [`DynamicConfig::corne_default`] in place, without
    /// a second config on the stack.
    pub fn reset_to_default(&mut self) {
        let Self {
            version,
            key_count,
            layers,
            hold_tap_profiles,
            combos,
            power_policy,
            display,
            dongle_power,
        } = self;
        *version = PROTOCOL_VERSION;
        *key_count = CorneMatrixMap::KEY_COUNT;
        for (index, layer) in layers.iter_mut().enumerate() {
            let keys = match index as u8 {
                corne::LAYER_BASE => &BASE_LAYER,
                corne::LAYER_NAV => &NAV_LAYER,
                corne::LAYER_NUM => &NUM_LAYER,
                corne::LAYER_SYSTEM => &SYSTEM_LAYER,
                _ => &TRANSPARENT_LAYER,
            };
            let (used, unused) = layer.split_at_mut(keys.len());
            used.copy_from_slice(keys);
            unused.fill(Action::NoOp);
        }
        for (slot, profile) in hold_tap_profiles.iter_mut().enumerate() {
            *profile = match slot as u8 {
                corne::HML_PROFILE_ID => HML_PROFILE,
                corne::HMR_PROFILE_ID => HMR_PROFILE,
                id => corne::unused_hold_tap_profile(id),
            };
        }
        for (slot, combo) in combos.iter_mut().enumerate() {
            *combo = unused_combo(slot as u8);
        }
        *power_policy = PowerPolicy::DEFAULT;
        *display = DisplaySettings::default();
        *dongle_power = DonglePower::DEFAULT;
    }

    /// The action stored at `key_index` on `layer`, or [`Action::NoOp`] if
    /// either index is out of range.
    pub fn action_at(&self, layer: u8, key_index: u8) -> Action {
        if key_index >= self.key_count {
            return Action::NoOp;
        }
        self.layers
            .get(layer as usize)
            .and_then(|keys| keys.get(key_index as usize))
            .copied()
            .unwrap_or(Action::NoOp)
    }

    /// The first `key_count` actions of `layer`, as carried by
    /// [`RpcResponse::Layer`](wren_protocol::RpcResponse::Layer).
    ///
    /// # Errors
    ///
    /// [`RpcError::InvalidLayer`] if `layer` is not below [`MAX_LAYERS`].
    pub fn layer_keys(&self, layer: u8) -> Result<LayerKeys, RpcError> {
        let keys = self
            .layers
            .get(layer as usize)
            .ok_or(RpcError::InvalidLayer)?;
        let count = (self.key_count as usize).min(MAX_KEYS);
        // `count` never exceeds the capacity of `LayerKeys`, `MAX_KEYS`.
        LayerKeys::from_slice(&keys[..count]).map_err(|_| RpcError::InvalidParameter)
    }

    /// The hold-tap profile in slot `id`.
    ///
    /// # Errors
    ///
    /// [`RpcError::InvalidProfileId`] if `id` is not below
    /// [`MAX_HOLD_TAP_PROFILES`].
    pub fn hold_tap_profile(&self, id: u8) -> Result<HoldTapProfile, RpcError> {
        self.hold_tap_profiles
            .get(id as usize)
            .copied()
            .ok_or(RpcError::InvalidProfileId)
    }

    /// The combo in slot `id`.
    ///
    /// # Errors
    ///
    /// [`RpcError::InvalidComboId`] if `id` is not below [`MAX_COMBOS`].
    pub fn combo(&self, id: u8) -> Result<&ComboDef, RpcError> {
        self.combos.get(id as usize).ok_or(RpcError::InvalidComboId)
    }

    /// Checks a `SetKey` request without applying it.
    ///
    /// # Errors
    ///
    /// - [`RpcError::InvalidLayer`] if `layer` is not below [`MAX_LAYERS`].
    /// - [`RpcError::InvalidKeyIndex`] if `key_index` is not below
    ///   `key_count`.
    /// - Any error of [`validate_action`].
    pub fn validate_set_key(
        &self,
        layer: u8,
        key_index: u8,
        action: &Action,
    ) -> Result<(), RpcError> {
        if layer as usize >= MAX_LAYERS {
            return Err(RpcError::InvalidLayer);
        }
        if key_index >= self.key_count || key_index as usize >= MAX_KEYS {
            return Err(RpcError::InvalidKeyIndex);
        }
        validate_action(action)
    }

    /// Stores `action` at `key_index` on `layer`.
    ///
    /// # Errors
    ///
    /// Same as [`DynamicConfig::validate_set_key`]; the config is unchanged
    /// on error.
    pub fn set_key(&mut self, layer: u8, key_index: u8, action: Action) -> Result<(), RpcError> {
        self.validate_set_key(layer, key_index, &action)?;
        self.layers[layer as usize][key_index as usize] = action;
        Ok(())
    }

    /// Checks a `SetHoldTapProfile` request without applying it.
    ///
    /// # Errors
    ///
    /// [`RpcError::InvalidProfileId`] if `profile.id` is not below
    /// [`MAX_HOLD_TAP_PROFILES`].
    pub fn validate_hold_tap_profile(&self, profile: &HoldTapProfile) -> Result<(), RpcError> {
        validate_hold_tap_profile_id(profile)
    }

    /// Replaces the hold-tap profile in slot `profile.id`.
    ///
    /// # Errors
    ///
    /// Same as [`DynamicConfig::validate_hold_tap_profile`]; the config is
    /// unchanged on error.
    pub fn set_hold_tap_profile(&mut self, profile: HoldTapProfile) -> Result<(), RpcError> {
        self.validate_hold_tap_profile(&profile)?;
        self.hold_tap_profiles[profile.id as usize] = profile;
        Ok(())
    }

    /// Checks a `SetCombo` request without applying it.
    ///
    /// # Errors
    ///
    /// - [`RpcError::InvalidComboId`] if `combo.id` is not below
    ///   [`MAX_COMBOS`].
    /// - [`RpcError::InvalidKeyIndex`] if a trigger key is not below
    ///   `key_count`.
    /// - [`RpcError::InvalidParameter`] if a trigger key is listed twice, or
    ///   if the combo is enabled with fewer than [`ComboDef::MIN_KEYS`]
    ///   trigger keys, or if its `timeout_ms` is 0.
    /// - Any error of [`validate_action`] for the combo's action.
    pub fn validate_combo(&self, combo: &ComboDef) -> Result<(), RpcError> {
        validate_combo_for(self.key_count, combo)
    }

    /// Replaces the combo in slot `combo.id`.
    ///
    /// # Errors
    ///
    /// Same as [`DynamicConfig::validate_combo`]; the config is unchanged on
    /// error.
    pub fn set_combo(&mut self, combo: ComboDef) -> Result<(), RpcError> {
        self.validate_combo(&combo)?;
        let slot = combo.id as usize;
        self.combos[slot] = combo;
        Ok(())
    }

    /// Checks a `SetPowerPolicy` request without applying it. Same as the
    /// free function [`validate_power_policy`].
    ///
    /// # Errors
    ///
    /// [`RpcError::InvalidParameter`]; see [`validate_power_policy`].
    pub fn validate_power_policy(&self, policy: &PowerPolicy) -> Result<(), RpcError> {
        validate_power_policy(policy)
    }

    /// Replaces the power policy.
    ///
    /// # Errors
    ///
    /// Same as [`validate_power_policy`]; the config is unchanged on error.
    pub fn set_power_policy(&mut self, policy: PowerPolicy) -> Result<(), RpcError> {
        validate_power_policy(&policy)?;
        self.power_policy = policy;
        Ok(())
    }

    /// Checks the whole config, as [`DynamicConfig::decode`] does for a blob
    /// read from flash.
    ///
    /// # Errors
    ///
    /// The first failure found, using the same [`RpcError`] the matching
    /// `set_*` method would return. A `key_count` of 0 or above [`MAX_KEYS`],
    /// a slot whose `id` differs from its index, and a non-[`Action::NoOp`]
    /// action at or above `key_count` are [`RpcError::InvalidParameter`].
    pub fn validate(&self) -> Result<(), RpcError> {
        validate_header(self.version, self.key_count)?;
        let key_count = self.key_count as usize;
        for layer in &self.layers {
            let (used, unused) = layer.split_at(key_count);
            used.iter().try_for_each(validate_action)?;
            if unused.iter().any(|action| *action != Action::NoOp) {
                return Err(RpcError::InvalidParameter);
            }
        }
        validate_rest(
            self.key_count,
            &self.hold_tap_profiles,
            &self.combos,
            &self.power_policy,
            &self.dongle_power,
            &self.display,
        )
    }

    /// Number of layers in use: up to and including the highest layer with
    /// any key that is not [`Action::Transparent`] (at least 1).
    pub fn used_layers(&self) -> u8 {
        let key_count = self.key_count as usize;
        self.layers
            .iter()
            .rposition(|layer| {
                layer[..key_count]
                    .iter()
                    .any(|action| *action != Action::Transparent)
            })
            .map_or(1, |highest| highest as u8 + 1)
    }

    /// Encodes the config for flash storage and returns the used prefix of
    /// `buf`. A buffer of [`DynamicConfig::MAX_ENCODED_LEN`] bytes always
    /// fits.
    ///
    /// # Errors
    ///
    /// [`CodecError::BufferTooSmall`] if `buf` is too short.
    pub fn encode<'a>(&self, buf: &'a mut [u8]) -> Result<&'a mut [u8], CodecError> {
        Ok(postcard::to_slice(self, buf)?)
    }

    /// Decodes and validates a config written by [`DynamicConfig::encode`].
    /// `bytes` must hold exactly one config.
    ///
    /// On any error the firmware should fall back to
    /// [`DynamicConfig::corne_default`].
    ///
    /// # Errors
    ///
    /// - [`ConfigError::VersionMismatch`] if the blob was written with
    ///   another [`PROTOCOL_VERSION`].
    /// - [`ConfigError::Codec`] if the blob is truncated, malformed or has
    ///   trailing bytes.
    /// - [`ConfigError::Invalid`] if [`DynamicConfig::validate`] fails.
    pub fn decode(bytes: &[u8]) -> Result<Self, ConfigError> {
        let mut config = Self::corne_default();
        config.decode_from(bytes)?;
        Ok(config)
    }

    /// [`DynamicConfig::decode`] into `self`, which any error leaves alone.
    /// Takes less stack than returning the config.
    ///
    /// The blob is parsed twice: once to check it without keeping the
    /// layers, then into `self`. Only the second pass writes, and it reads
    /// the same bytes the first pass accepted, so no second config ever
    /// sits on the stack.
    ///
    /// # Errors
    ///
    /// As for [`DynamicConfig::decode`].
    #[inline(never)]
    pub fn decode_from(&mut self, bytes: &[u8]) -> Result<(), ConfigError> {
        // The version is the first field, so it can be checked before the
        // rest of a possibly incompatible schema is parsed.
        let (found, _) = postcard::take_from_bytes::<u16>(bytes)
            .map_err(|error| ConfigError::Codec(error.into()))?;
        if found != PROTOCOL_VERSION {
            return Err(ConfigError::VersionMismatch { found });
        }
        let checked = Checked::from_bytes(bytes)?;
        checked.apply(self, bytes)
    }
}

/// A stored config blob with each layer reduced to what
/// [`DynamicConfig::validate`] needs to know about it. It reads the same
/// fields, with the same types and in the same order, as `DynamicConfig`'s
/// `Deserialize`.
#[derive(Deserialize)]
struct Checked {
    version: u16,
    key_count: u8,
    #[serde(deserialize_with = "layers_serde::digest")]
    layers: [layers_serde::LayerDigest; MAX_LAYERS],
    hold_tap_profiles: [HoldTapProfile; MAX_HOLD_TAP_PROFILES],
    combos: [ComboDef; MAX_COMBOS],
    power_policy: PowerPolicy,
}

impl Checked {
    /// Parses and validates a whole blob, with the same result
    /// [`DynamicConfig::decode`] had when it decoded into a whole config.
    #[inline(never)]
    fn from_bytes(bytes: &[u8]) -> Result<Self, ConfigError> {
        let (checked, rest) = postcard::take_from_bytes::<Self>(bytes)
            .map_err(|error| ConfigError::Codec(error.into()))?;
        if !rest.is_empty() {
            return Err(ConfigError::Codec(CodecError::TrailingBytes));
        }
        checked.validate().map_err(ConfigError::Invalid)?;
        Ok(checked)
    }

    /// [`DynamicConfig::validate`] of the config this blob decodes to. The
    /// settings stored apart decode to their defaults.
    fn validate(&self) -> Result<(), RpcError> {
        validate_header(self.version, self.key_count)?;
        let key_count = self.key_count as usize;
        for layer in &self.layers {
            layer.validate(key_count)?;
        }
        validate_rest(
            self.key_count,
            &self.hold_tap_profiles,
            &self.combos,
            &self.power_policy,
            &DonglePower::default(),
            &DisplaySettings::default(),
        )
    }

    /// Writes the checked config into `config`, reading the layers from
    /// `bytes` again.
    #[inline(never)]
    fn apply(self, config: &mut DynamicConfig, bytes: &[u8]) -> Result<(), ConfigError> {
        use serde::de::DeserializeSeed;

        // `from_bytes` already parsed this prefix of `bytes` successfully
        // with the same steps, so this cannot fail.
        let mut de = postcard::Deserializer::from_bytes(bytes);
        u16::deserialize(&mut de)
            .and_then(|_| u8::deserialize(&mut de))
            .and_then(|_| layers_serde::LayersSeed(&mut config.layers).deserialize(&mut de))
            .map_err(|error| ConfigError::Codec(error.into()))?;
        let Self {
            version,
            key_count,
            layers: _,
            hold_tap_profiles,
            combos,
            power_policy,
        } = self;
        config.version = version;
        config.key_count = key_count;
        config.hold_tap_profiles = hold_tap_profiles;
        config.combos = combos;
        config.power_policy = power_policy;
        config.display = DisplaySettings::default();
        config.dongle_power = DonglePower::default();
        Ok(())
    }
}

/// A factory (disabled) combo slot.
fn unused_combo(id: u8) -> ComboDef {
    ComboDef {
        id,
        enabled: false,
        layer_mask: ComboDef::ALL_LAYERS,
        timeout_ms: DEFAULT_COMBO_TIMEOUT_MS,
        keys: ComboKeys::new(),
        action: Action::NoOp,
    }
}

/// The checks of [`DynamicConfig::validate`] that come before the layers.
fn validate_header(version: u16, key_count: u8) -> Result<(), RpcError> {
    if version != PROTOCOL_VERSION || key_count == 0 || key_count as usize > MAX_KEYS {
        return Err(RpcError::InvalidParameter);
    }
    Ok(())
}

/// The checks of [`DynamicConfig::validate`] that come after the layers.
fn validate_rest(
    key_count: u8,
    hold_tap_profiles: &[HoldTapProfile; MAX_HOLD_TAP_PROFILES],
    combos: &[ComboDef; MAX_COMBOS],
    power_policy: &PowerPolicy,
    dongle_power: &DonglePower,
    display: &DisplaySettings,
) -> Result<(), RpcError> {
    for (slot, profile) in hold_tap_profiles.iter().enumerate() {
        if profile.id as usize != slot {
            return Err(RpcError::InvalidParameter);
        }
        validate_hold_tap_profile_id(profile)?;
    }
    for (slot, combo) in combos.iter().enumerate() {
        if combo.id as usize != slot {
            return Err(RpcError::InvalidParameter);
        }
        validate_combo_for(key_count, combo)?;
    }
    validate_power_policy(power_policy)?;
    validate_dongle_power(dongle_power)?;
    validate_display(display)
}

/// [`DynamicConfig::validate_hold_tap_profile`], which needs no config.
fn validate_hold_tap_profile_id(profile: &HoldTapProfile) -> Result<(), RpcError> {
    if profile.id as usize >= MAX_HOLD_TAP_PROFILES {
        return Err(RpcError::InvalidProfileId);
    }
    Ok(())
}

/// [`DynamicConfig::validate_combo`] for a board with `key_count` keys.
fn validate_combo_for(key_count: u8, combo: &ComboDef) -> Result<(), RpcError> {
    if combo.id as usize >= MAX_COMBOS {
        return Err(RpcError::InvalidComboId);
    }
    for (i, key) in combo.keys.iter().enumerate() {
        if *key >= key_count || *key as usize >= MAX_KEYS {
            return Err(RpcError::InvalidKeyIndex);
        }
        if combo.keys[..i].contains(key) {
            return Err(RpcError::InvalidParameter);
        }
    }
    if combo.enabled && combo.keys.len() < ComboDef::MIN_KEYS {
        return Err(RpcError::InvalidParameter);
    }
    if combo.timeout_ms == 0 {
        return Err(RpcError::InvalidParameter);
    }
    validate_action(&combo.action)
}

/// Checks that an [`Action`] only references things that exist.
///
/// # Errors
///
/// - [`RpcError::InvalidLayer`] if a layer index is not below [`MAX_LAYERS`].
/// - [`RpcError::InvalidProfileId`] if a hold-tap profile id is not below
///   [`MAX_HOLD_TAP_PROFILES`].
/// - [`RpcError::InvalidParameter`] if a key code is in the reserved range
///   (see [`KeyCode::is_valid`](wren_protocol::KeyCode::is_valid)) or a BLE
///   profile is not below [`MAX_BT_PROFILES`].
pub fn validate_action(action: &Action) -> Result<(), RpcError> {
    let layer_ok = |layer: u8| {
        if (layer as usize) < MAX_LAYERS {
            Ok(())
        } else {
            Err(RpcError::InvalidLayer)
        }
    };
    let profile_ok = |id: u8| {
        if (id as usize) < MAX_HOLD_TAP_PROFILES {
            Ok(())
        } else {
            Err(RpcError::InvalidProfileId)
        }
    };
    let codes_ok = |valid: bool| {
        if valid {
            Ok(())
        } else {
            Err(RpcError::InvalidParameter)
        }
    };

    match *action {
        Action::NoOp
        | Action::Transparent
        | Action::BtClear
        | Action::OutputToggle
        | Action::Bootloader
        | Action::BootloaderOn(_)
        | Action::SleepNow => Ok(()),
        Action::Key { code, .. } => codes_ok(code.is_valid()),
        Action::MomentaryLayer(layer) | Action::ToggleLayer(layer) => layer_ok(layer),
        Action::HoldTap {
            profile_id,
            hold_code,
            tap_code,
            ..
        } => {
            profile_ok(profile_id)?;
            codes_ok(hold_code.is_valid() && tap_code.is_valid())
        }
        Action::LayerTap {
            profile_id,
            layer,
            tap_code,
            ..
        } => {
            profile_ok(profile_id)?;
            layer_ok(layer)?;
            codes_ok(tap_code.is_valid())
        }
        Action::BtSelect(profile) | Action::BtDisconnect(profile) => {
            codes_ok((profile as usize) < MAX_BT_PROFILES)
        }
    }
}

/// Checks a [`PowerPolicy`] against what the nRF52840 radio and the power
/// state machine can honor:
///
/// - `split_tx_power_dbm` and `host_tx_power_dbm` are in
///   [`ALLOWED_TX_POWER_DBM`].
/// - `short_idle_subrate` and `deep_idle_subrate` are within
///   [`MIN_SUBRATE`]`..=`[`MAX_SUBRATE`].
/// - `short_idle_ms`, `deep_idle_ms` and `sleep_timeout_ms` increase in that
///   order, not counting those that are 0 (tier disabled).
/// - `debounce_press_ms <= `[`MAX_DEBOUNCE_PRESS_MS`] and
///   `debounce_release_ms <= `[`MAX_DEBOUNCE_RELEASE_MS`].
/// - `battery_report_interval_s >= `[`MIN_BATTERY_REPORT_INTERVAL_S`].
///
/// # Errors
///
/// [`RpcError::InvalidParameter`] if any rule is violated.
pub fn validate_power_policy(policy: &PowerPolicy) -> Result<(), RpcError> {
    let tx_power_ok = |dbm: i8| ALLOWED_TX_POWER_DBM.contains(&dbm);

    let valid = tx_power_ok(policy.split_tx_power_dbm)
        && tx_power_ok(policy.host_tx_power_dbm)
        && tiers_ok(
            [
                policy.short_idle_ms,
                policy.deep_idle_ms,
                policy.sleep_timeout_ms,
            ],
            [policy.short_idle_subrate, policy.deep_idle_subrate],
        )
        && policy.debounce_press_ms <= MAX_DEBOUNCE_PRESS_MS
        && policy.debounce_release_ms <= MAX_DEBOUNCE_RELEASE_MS
        && policy.battery_report_interval_s >= MIN_BATTERY_REPORT_INTERVAL_S;

    if valid {
        Ok(())
    } else {
        Err(RpcError::InvalidParameter)
    }
}

/// Checks a [`DonglePower`] by the same rules as the tiers in
/// [`validate_power_policy`].
///
/// # Errors
///
/// [`RpcError::InvalidParameter`] if any rule is violated.
pub fn validate_dongle_power(power: &DonglePower) -> Result<(), RpcError> {
    tiers_ok(
        [
            power.short_idle_ms,
            power.deep_idle_ms,
            power.sleep_timeout_ms,
        ],
        [power.short_idle_subrate, power.deep_idle_subrate],
    )
    .then_some(())
    .ok_or(RpcError::InvalidParameter)
}

/// Whether the enabled (nonzero) idle times increase and the subrate factors
/// are in range.
fn tiers_ok(times_ms: [u32; 3], subrates: [u16; 2]) -> bool {
    times_ms
        .into_iter()
        .filter(|&ms| ms != 0)
        .is_sorted_by(|a, b| a < b)
        && subrates
            .iter()
            .all(|factor| (MIN_SUBRATE..=MAX_SUBRATE).contains(factor))
}

/// Checks [`DisplaySettings`] apart from the screen index, which only the
/// firmware can check against its screen count.
///
/// # Errors
///
/// [`RpcError::InvalidParameter`] unless `brightness_pct` is `1..=100` and
/// every name is printable ASCII.
pub fn validate_display(settings: &DisplaySettings) -> Result<(), RpcError> {
    if (1..=100).contains(&settings.brightness_pct) && settings.names_printable() {
        Ok(())
    } else {
        Err(RpcError::InvalidParameter)
    }
}

/// `serde` support for [`Layers`]: a tuple of [`MAX_LAYERS`] length-prefixed
/// action lists, each with its trailing [`Action::NoOp`] entries trimmed.
///
/// `serde` only implements its traits for arrays of up to 32 elements, and a
/// plain 64-element tuple would store 22 unused positions per layer on a
/// 42-key board.
mod layers_serde {
    use core::fmt;

    use serde::de::{self, DeserializeSeed, Deserializer, SeqAccess, Visitor};
    use serde::ser::{Serialize, SerializeTuple, Serializer};
    use wren_protocol::{Action, MAX_KEYS, MAX_LAYERS, RpcError};

    use super::{Layers, validate_action};

    /// One layer without its trailing `NoOp` entries.
    struct Trimmed<'a>(&'a [Action; MAX_KEYS]);

    impl Serialize for Trimmed<'_> {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let len = self
                .0
                .iter()
                .rposition(|action| *action != Action::NoOp)
                .map_or(0, |last| last + 1);
            serializer.collect_seq(&self.0[..len])
        }
    }

    pub fn serialize<S: Serializer>(layers: &Layers, serializer: S) -> Result<S::Ok, S::Error> {
        let mut tuple = serializer.serialize_tuple(MAX_LAYERS)?;
        for layer in layers {
            tuple.serialize_element(&Trimmed(layer))?;
        }
        tuple.end()
    }

    /// What a layer is filled with: its actions, or a [`LayerDigest`].
    pub trait LayerSink {
        /// Back to an all-[`Action::NoOp`] layer.
        fn clear(&mut self);
        /// Stores `action` at `position`, which is below `MAX_KEYS`.
        fn put(&mut self, position: usize, action: Action);
    }

    impl LayerSink for [Action; MAX_KEYS] {
        fn clear(&mut self) {
            self.fill(Action::NoOp);
        }

        fn put(&mut self, position: usize, action: Action) {
            self[position] = action;
        }
    }

    /// What [`DynamicConfig::validate`](super::DynamicConfig::validate)
    /// needs to know about a layer, for any `key_count`.
    #[derive(Clone, Copy, Default)]
    pub struct LayerDigest {
        /// The first position whose action `validate_action` rejects, and
        /// why.
        first_invalid: Option<(usize, RpcError)>,
        /// The last position that is not `Action::NoOp`.
        last_used: Option<usize>,
    }

    impl LayerSink for LayerDigest {
        fn clear(&mut self) {
            *self = Self::default();
        }

        fn put(&mut self, position: usize, action: Action) {
            if self.first_invalid.is_none()
                && let Err(error) = validate_action(&action)
            {
                self.first_invalid = Some((position, error));
            }
            if action != Action::NoOp {
                self.last_used = Some(position);
            }
        }
    }

    impl LayerDigest {
        /// The layer check of `validate`: the first used position with an
        /// invalid action, else an unused position that is not `NoOp`.
        /// `Action::NoOp` is always valid, so an invalid action at or above
        /// `key_count` is also an unused position that is not `NoOp`.
        pub fn validate(&self, key_count: usize) -> Result<(), RpcError> {
            if let Some((position, error)) = self.first_invalid
                && position < key_count
            {
                return Err(error);
            }
            if self.last_used.is_some_and(|position| position >= key_count) {
                return Err(RpcError::InvalidParameter);
            }
            Ok(())
        }
    }

    /// Fills one layer from a list of at most `MAX_KEYS` actions.
    struct LayerSeed<'a, S>(&'a mut S);

    impl<'de, S: LayerSink> DeserializeSeed<'de> for LayerSeed<'_, S> {
        type Value = ();

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
            deserializer.deserialize_seq(self)
        }
    }

    impl<'de, S: LayerSink> Visitor<'de> for LayerSeed<'_, S> {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "at most {MAX_KEYS} actions")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            let mut len = 0;
            while let Some(action) = seq.next_element::<Action>()? {
                if len >= MAX_KEYS {
                    return Err(de::Error::invalid_length(len + 1, &self));
                }
                self.0.put(len, action);
                len += 1;
            }
            Ok(())
        }
    }

    /// Fills all [`MAX_LAYERS`] layers in place, each cleared first.
    pub struct LayersSeed<'a, S>(pub &'a mut [S; MAX_LAYERS]);

    impl<'de, S: LayerSink> DeserializeSeed<'de> for LayersSeed<'_, S> {
        type Value = ();

        fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
            deserializer.deserialize_tuple(MAX_LAYERS, self)
        }
    }

    impl<'de, S: LayerSink> Visitor<'de> for LayersSeed<'_, S> {
        type Value = ();

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "{MAX_LAYERS} layers")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            for index in 0..MAX_LAYERS {
                let layer = &mut self.0[index];
                layer.clear();
                seq.next_element_seed(LayerSeed(layer))?
                    .ok_or_else(|| de::Error::invalid_length(index, &self))?;
            }
            Ok(())
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Layers, D::Error> {
        let mut layers = [[Action::NoOp; MAX_KEYS]; MAX_LAYERS];
        LayersSeed(&mut layers).deserialize(deserializer)?;
        Ok(layers)
    }

    /// Reads the layers like [`deserialize`] but keeps only a
    /// [`LayerDigest`] of each.
    pub fn digest<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<[LayerDigest; MAX_LAYERS], D::Error> {
        let mut digests = [LayerDigest::default(); MAX_LAYERS];
        LayersSeed(&mut digests).deserialize(deserializer)?;
        Ok(digests)
    }
}

#[cfg(test)]
mod tests;
