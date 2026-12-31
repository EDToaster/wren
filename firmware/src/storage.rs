//! Persistent storage: dynamic config, display and dongle power settings, BLE
//! bonds and split peer addresses.
//!
//! Everything lives in one `sequential-storage` map inside the dedicated
//! 32 KB partition `_storage_start.._storage_end` (`0x000EC000..0x000F4000`,
//! 8 x 4 KB pages, see `memory/`). All flash access goes through
//! [`nrf_mpsl::Flash`], which schedules every write and (partial) erase inside
//! an MPSL timeslot so it never collides with radio events of the active BLE
//! links.
//!
//! # Layout
//!
//! | Key byte | Item |
//! | --- | --- |
//! | `0x01` | Config manifest: active bank, blob length and CRC-32 |
//! | `0x10 \| bank << 3 \| index` | Config blob fragment `index` of bank `0..=1` |
//! | `0x20 + slot` | `trouble_host::BondInformation`, slots `0..=5` |
//! | `0x30 + slot` | Split peer `trouble_host::Address`, slots `0..=1` |
//! | `0x40 + slot` | HOGP CCCD subscription mask (`u8`) of host slot `0..=3` |
//! | `0x48 + slot` | Host slot `0..=3`'s last trusted link came from a private address (`bool`) |
//! | `0x50` | `wren_protocol::DisplaySettings`, saved along with the config |
//! | `0x51` | `wren_protocol::DonglePower`, saved along with the config |
//!
//! Bond slots `0..=3` belong to the BLE host profiles and slots `4..=5` to the
//! split links (`4 + split slot`).
//!
//! # Atomic config updates
//!
//! A [`DynamicConfig`] blob can grow beyond one flash page (up to
//! [`DynamicConfig::MAX_ENCODED_LEN`] bytes for a full 64-key board), and
//! `sequential-storage` items must fit in a page. The blob is therefore split
//! into [`CONFIG_FRAGMENT_LEN`]-byte fragments written to the inactive one of
//! two banks. Only after every fragment is on flash is the manifest switched
//! to the new bank. A reset or power loss at any point leaves either the old
//! or the new config readable, never a mix; the CRC-32 in the manifest
//! rejects anything that does not match byte for byte.

use embassy_sync::{blocking_mutex::raw::ThreadModeRawMutex, mutex::Mutex};
use nrf_mpsl::{Flash, FlashError};
use sequential_storage::{
    cache::{
        Cache, key_pointers::ArrayKeyPointers, page_pointers::ArrayPagePointers,
        page_states::ArrayPageStates,
    },
    map::{Key, MapConfig, MapStorage, SerializationError},
};
use serde::{Serialize, de::DeserializeOwned};
use trouble_host::{Address, BondInformation};
use wren_core::DynamicConfig;
use wren_protocol::{DisplaySettings, DonglePower};

/// The store shared between the tasks that persist config and bonds.
pub type SharedStore = Mutex<ThreadModeRawMutex, Store>;

/// First byte of the storage partition (`_storage_start` in `memory.x`).
pub const STORAGE_START: u32 = 0x000E_C000;
/// One past the last byte of the storage partition (`_storage_end`).
pub const STORAGE_END: u32 = 0x000F_4000;
/// nRF52840 flash page (erase unit) size.
const PAGE_SIZE: u32 = 4096;
/// Pages in the storage partition.
const PAGE_COUNT: usize = ((STORAGE_END - STORAGE_START) / PAGE_SIZE) as usize;

/// Bond slots: `0..=3` BLE host profiles, `4..=5` split links.
pub const BOND_SLOTS: u8 = 6;
/// First bond slot used by the split links (`SPLIT_BOND_BASE + split slot`).
pub const SPLIT_BOND_BASE: u8 = 4;
/// Split peer address slots.
pub const PEER_SLOTS: u8 = 2;
/// Host bond slots (`0..=3`) that carry a persisted HOGP CCCD mask.
pub const HOST_SLOTS: u8 = SPLIT_BOND_BASE;

/// Size of one config blob fragment.
pub const CONFIG_FRAGMENT_LEN: usize = 1024;
/// Most fragments one config blob needs.
const CONFIG_FRAGMENTS: usize = DynamicConfig::MAX_ENCODED_LEN.div_ceil(CONFIG_FRAGMENT_LEN);
/// Largest serialized key + value, rounded up to the 4-byte flash word, with
/// one spare word. Bonds, peers and the manifest are far smaller.
const DATA_BUFFER_LEN: usize = (1 + CONFIG_FRAGMENT_LEN).next_multiple_of(4) + 4;
/// Keys the cache tracks: manifest, both banks of fragments, display and
/// dongle power settings, bonds, peers, and two per host slot.
const CACHED_KEYS: usize =
    3 + 2 * CONFIG_FRAGMENTS + BOND_SLOTS as usize + PEER_SLOTS as usize + 2 * HOST_SLOTS as usize;

const _: () = {
    // Small items are encoded into `Store::value`.
    assert!(DisplaySettings::MAX_ENCODED_LEN <= 128);
    // The fragment index lives in the low three bits of its key byte.
    assert!(CONFIG_FRAGMENTS <= 8);
    // The manifest records the blob length as `u16`.
    assert!(DynamicConfig::MAX_ENCODED_LEN <= u16::MAX as usize);
    assert!(STORAGE_START.is_multiple_of(PAGE_SIZE) && STORAGE_END.is_multiple_of(PAGE_SIZE));
    // `sequential-storage` keeps one page free for garbage collection; the
    // live data (two config banks plus bonds) must fit in the rest with room
    // to spare so a save never runs out of space.
    assert!(
        2 * CONFIG_FRAGMENTS * (CONFIG_FRAGMENT_LEN + 16) < (PAGE_COUNT - 2) * PAGE_SIZE as usize
    );
};

/// A `sequential-storage` map key: one byte, see the module docs for the
/// layout. Unknown key bytes (written by other firmware versions) still
/// decode so they never break lookups or garbage collection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StorageKey(u8);

impl StorageKey {
    /// The config manifest.
    pub const CONFIG_MANIFEST: Self = Self(0x01);

    /// Fragment `index` of config bank `bank`.
    pub const fn config_fragment(bank: u8, index: u8) -> Self {
        Self(0x10 | (bank & 1) << 3 | (index & 0x07))
    }

    /// Bond slot `slot` (`0..=5`).
    pub const fn bond(slot: u8) -> Self {
        Self(0x20 + slot)
    }

    /// Split peer address slot `slot` (`0..=1`).
    pub const fn peer(slot: u8) -> Self {
        Self(0x30 + slot)
    }

    /// HOGP CCCD subscription mask of host slot `slot` (`0..=3`).
    pub const fn host_cccd(slot: u8) -> Self {
        Self(0x40 + slot)
    }

    /// Whether host slot `slot` (`0..=3`) last connected from a private
    /// address.
    pub const fn host_private(slot: u8) -> Self {
        Self(0x48 + slot)
    }

    /// The display settings.
    pub const DISPLAY: Self = Self(0x50);

    /// The dongle's own power settings.
    pub const DONGLE_POWER: Self = Self(0x51);
}

impl Key for StorageKey {
    fn serialize_into(&self, buffer: &mut [u8]) -> Result<usize, SerializationError> {
        *buffer
            .first_mut()
            .ok_or(SerializationError::BufferTooSmall)? = self.0;
        Ok(1)
    }

    fn deserialize_from(buffer: &[u8]) -> Result<(Self, usize), SerializationError> {
        let byte = *buffer.first().ok_or(SerializationError::BufferTooSmall)?;
        Ok((Self(byte), 1))
    }

    fn get_len(_buffer: &[u8]) -> Result<usize, SerializationError> {
        Ok(1)
    }
}

/// Points at the active config bank.
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
struct Manifest {
    /// Bank holding the current blob, `0` or `1`.
    bank: u8,
    /// Blob length in bytes.
    len: u16,
    /// CRC-32 (IEEE) of the blob.
    crc: u32,
}

/// Why a storage operation failed.
#[derive(Debug)]
pub enum StorageError {
    /// Flash access or map bookkeeping failed.
    Flash(sequential_storage::Error<FlashError>),
    /// A value did not fit its buffer or could not be (de)serialized.
    Codec,
    /// The slot number is out of range.
    InvalidSlot,
}

impl From<sequential_storage::Error<FlashError>> for StorageError {
    fn from(error: sequential_storage::Error<FlashError>) -> Self {
        Self::Flash(error)
    }
}

type StoreCache = Cache<
    ArrayPageStates<PAGE_COUNT>,
    ArrayPagePointers<PAGE_COUNT>,
    ArrayKeyPointers<StorageKey, CACHED_KEYS>,
    StorageKey,
>;

/// Word-aligned scratch buffer: `nrf_mpsl::Flash::write` reads its source as
/// `u32` words.
#[repr(C, align(4))]
struct Aligned<const N: usize>([u8; N]);

/// Persistent key-value store over the MPSL-coordinated flash.
pub struct Store {
    map: MapStorage<StorageKey, Flash<'static>, StoreCache>,
    /// `sequential-storage` scratch for one serialized key + value.
    data: Aligned<DATA_BUFFER_LEN>,
    /// Encoded small values (bonds, peers, manifest).
    value: [u8; 128],
}

/// Encoded config blob, outside [`Store`] so that only firmware which loads
/// or saves a config links it: the split peripheral never does, and LTO
/// leaves this out of its RAM.
static BLOB: Mutex<ThreadModeRawMutex, [u8; DynamicConfig::MAX_ENCODED_LEN]> =
    Mutex::new([0; DynamicConfig::MAX_ENCODED_LEN]);

impl Store {
    /// Wraps the MPSL flash driver. Nothing is read until the first call.
    ///
    /// # Panics
    ///
    /// If [`STORAGE_START`]`..`[`STORAGE_END`] disagrees with the
    /// `_storage_start` / `_storage_end` symbols of `memory.x`, so a linker
    /// script change can never make the store erase the wrong pages.
    pub fn new(flash: Flash<'static>) -> Self {
        #[cfg(target_os = "none")]
        {
            unsafe extern "C" {
                static _storage_start: u8;
                static _storage_end: u8;
            }
            let start = &raw const _storage_start as usize as u32;
            let end = &raw const _storage_end as usize as u32;
            assert!(
                start == STORAGE_START && end == STORAGE_END,
                "storage partition drifted from memory.x"
            );
        }
        let cache = Cache::new(
            ArrayPageStates::new(),
            ArrayPagePointers::new(),
            ArrayKeyPointers::new(),
        );
        Self {
            map: MapStorage::new(
                flash,
                const { MapConfig::new(STORAGE_START..STORAGE_END) },
                cache,
            ),
            data: Aligned([0; DATA_BUFFER_LEN]),
            value: [0; 128],
        }
    }

    // ----- Dynamic config -------------------------------------------------

    /// Loads the saved config into `cfg`, which keeps the factory default when
    /// none is stored or the stored one is unreadable or from another schema
    /// version. Leaves the config where the caller keeps it rather than
    /// returning it through the caller's stack.
    pub async fn load_config_into(&mut self, cfg: &mut DynamicConfig) {
        {
            let mut blob = BLOB.lock().await;
            if let Some(len) = self.stored_blob(&mut *blob).await {
                let _ = cfg.decode_from(&blob[..len]);
            }
        }
        cfg.display = self.stored_display().await.unwrap_or_default();
        cfg.dongle_power = self.stored_dongle_power().await.unwrap_or_default();
    }

    /// The saved display settings, if valid ones are stored.
    pub async fn stored_display(&mut self) -> Option<DisplaySettings> {
        let stored: DisplaySettings = self.get(StorageKey::DISPLAY).await.ok()??;
        wren_core::config::validate_display(&stored)
            .is_ok()
            .then_some(stored)
    }

    /// Saves `screen` as the chosen screen design, leaving the rest of the
    /// saved settings, and the saved config, as they are. Nothing is written
    /// if the flash cannot be read: defaults in place of saved settings
    /// that may well be fine would lose the names.
    pub async fn save_screen(&mut self, screen: u8) -> bool {
        let stored = match self.get::<DisplaySettings>(StorageKey::DISPLAY).await {
            Err(StorageError::Flash(_)) => return false,
            stored => stored.ok().flatten(),
        };
        let stored = stored.filter(|d| wren_core::config::validate_display(d).is_ok());
        // What `save_display` would read back: not read twice.
        if stored.as_ref().is_some_and(|d| d.screen == screen) {
            return true;
        }
        let mut display = stored.unwrap_or_default();
        display.screen = screen;
        self.put(StorageKey::DISPLAY, &display).await.is_ok()
    }

    /// An unchanged value is not rewritten.
    async fn save_display(&mut self, display: &DisplaySettings) -> bool {
        if self.stored_display().await.as_ref() == Some(display) {
            return true;
        }
        self.put(StorageKey::DISPLAY, display).await.is_ok()
    }

    /// The saved dongle power settings, if valid ones are stored.
    async fn stored_dongle_power(&mut self) -> Option<DonglePower> {
        let stored: DonglePower = self.get(StorageKey::DONGLE_POWER).await.ok()??;
        wren_core::config::validate_dongle_power(&stored)
            .is_ok()
            .then_some(stored)
    }

    /// An unchanged value is not rewritten, nor are the defaults written
    /// where nothing is stored.
    async fn save_dongle_power(&mut self, power: &DonglePower) -> bool {
        match self.get::<DonglePower>(StorageKey::DONGLE_POWER).await {
            Ok(Some(stored)) if stored == *power => return true,
            Ok(None) if *power == DonglePower::DEFAULT => return true,
            _ => {}
        }
        self.put(StorageKey::DONGLE_POWER, power).await.is_ok()
    }

    /// Reads the saved config, as encoded, into `blob` and returns its
    /// length, if a whole one is stored.
    async fn stored_blob(&mut self, blob: &mut [u8]) -> Option<usize> {
        let manifest = self.manifest().await.ok()??;
        let len = manifest.len as usize;
        if len > blob.len() {
            return None;
        }
        for (index, start) in (0..len).step_by(CONFIG_FRAGMENT_LEN).enumerate() {
            let end = len.min(start + CONFIG_FRAGMENT_LEN);
            let key = StorageKey::config_fragment(manifest.bank, index as u8);
            let fragment = self
                .map
                .fetch_item::<&[u8]>(&mut self.data.0, &key)
                .await
                .ok()??;
            if fragment.len() != end - start {
                return None;
            }
            blob[start..end].copy_from_slice(fragment);
        }
        if crc32(&blob[..len]) != manifest.crc {
            return None;
        }
        Some(len)
    }

    /// Persists `cfg` atomically, then its display and dongle power settings,
    /// each on its own. Returns `false` if any of them was not saved; those
    /// from there on are as they were.
    pub async fn save_config(&mut self, cfg: &DynamicConfig) -> bool {
        self.try_save_config(cfg).await.is_ok()
            && self.save_display(&cfg.display).await
            && self.save_dongle_power(&cfg.dongle_power).await
    }

    /// [`Store::save_config`] with the failure reason.
    pub async fn try_save_config(&mut self, cfg: &DynamicConfig) -> Result<(), StorageError> {
        let mut blob = BLOB.lock().await;
        let len = cfg
            .encode(&mut *blob)
            .map_err(|_| StorageError::Codec)?
            .len();
        let crc = crc32(&blob[..len]);
        let current = self.manifest().await?;
        if let Some(current) = current
            && current.len as usize == len
            && current.crc == crc
        {
            // Byte-identical to what is already stored: spare the flash.
            return Ok(());
        }
        let bank = current.map_or(0, |m| m.bank ^ 1);
        for (index, start) in (0..len).step_by(CONFIG_FRAGMENT_LEN).enumerate() {
            let end = len.min(start + CONFIG_FRAGMENT_LEN);
            let key = StorageKey::config_fragment(bank, index as u8);
            let fragment: &[u8] = &blob[start..end];
            self.map
                .store_item(&mut self.data.0, &key, &fragment)
                .await?;
        }
        let manifest = Manifest {
            bank,
            len: len as u16,
            crc,
        };
        self.put(StorageKey::CONFIG_MANIFEST, &manifest).await
    }

    /// Forgets the saved config so the next boot uses the factory default.
    pub async fn clear_config(&mut self) -> bool {
        self.try_clear_config().await.is_ok()
    }

    /// [`Store::clear_config`] with the failure reason.
    pub async fn try_clear_config(&mut self) -> Result<(), StorageError> {
        // The manifest goes first: once it is gone no fragment is reachable.
        self.map
            .remove_item(&mut self.data.0, &StorageKey::CONFIG_MANIFEST)
            .await?;
        for bank in 0..2 {
            for index in 0..CONFIG_FRAGMENTS as u8 {
                let key = StorageKey::config_fragment(bank, index);
                self.map.remove_item(&mut self.data.0, &key).await?;
            }
        }
        Ok(())
    }

    // ----- BLE bonds ------------------------------------------------------

    /// The bond stored in `slot` (`0..=3` host profiles, `4..=5` split).
    /// Read or decode failures also yield `None`; use
    /// [`Store::try_load_bond`] to tell them apart from an empty slot.
    pub async fn load_bond(&mut self, slot: u8) -> Option<BondInformation> {
        self.try_load_bond(slot).await.ok().flatten()
    }

    /// Strict [`Store::load_bond`]: `Ok(None)` only for an empty slot. Flash
    /// or decode failures are `Err`, so callers can fail closed instead of
    /// treating unreadable credentials as a free slot.
    pub async fn try_load_bond(
        &mut self,
        slot: u8,
    ) -> Result<Option<BondInformation>, StorageError> {
        if slot >= BOND_SLOTS {
            return Err(StorageError::InvalidSlot);
        }
        self.get(StorageKey::bond(slot)).await
    }

    /// Stores `bond` in `slot`, replacing any previous bond there.
    pub async fn save_bond(&mut self, slot: u8, bond: &BondInformation) -> bool {
        if slot >= BOND_SLOTS {
            return false;
        }
        self.put(StorageKey::bond(slot), bond).await.is_ok()
    }

    /// Deletes the bond in `slot`, then what is kept for its host. Clearing
    /// an empty slot succeeds.
    pub async fn clear_bond(&mut self, slot: u8) -> bool {
        if slot >= BOND_SLOTS || self.remove(StorageKey::bond(slot)).await.is_err() {
            return false;
        }
        self.forget_host(slot).await;
        true
    }

    /// Deletes the CCCD mask and privacy record of host slot `slot`, if it
    /// is one, once a new host has replaced the old one. Best effort: the
    /// new host overwrites what is left with its own.
    pub async fn forget_host(&mut self, slot: u8) {
        if slot < HOST_SLOTS {
            let _ = self.remove(StorageKey::host_cccd(slot)).await;
            let _ = self.remove(StorageKey::host_private(slot)).await;
        }
    }

    // ----- HOGP CCCD subscriptions ----------------------------------------

    /// The persisted CCCD subscription mask of host slot `slot` (`0..=3`).
    /// `Ok(None)` only if none is stored; flash or decode failures are `Err`.
    pub async fn try_load_host_cccd(&mut self, slot: u8) -> Result<Option<u8>, StorageError> {
        if slot >= HOST_SLOTS {
            return Err(StorageError::InvalidSlot);
        }
        self.get(StorageKey::host_cccd(slot)).await
    }

    /// Persists the CCCD subscription mask of host slot `slot` (`0..=3`).
    /// An unchanged mask is not rewritten, sparing the flash.
    pub async fn save_host_cccd(&mut self, slot: u8, mask: u8) -> bool {
        if slot >= HOST_SLOTS {
            return false;
        }
        let key = StorageKey::host_cccd(slot);
        if let Ok(Some(stored)) = self.get::<u8>(key).await
            && stored == mask
        {
            return true;
        }
        self.put(key, &mask).await.is_ok()
    }

    // ----- Host address privacy --------------------------------------------

    /// Whether the host of slot `slot` (`0..=3`) last connected from a
    /// private address, if that was recorded.
    pub async fn load_host_private(&mut self, slot: u8) -> Option<bool> {
        if slot >= HOST_SLOTS {
            return None;
        }
        self.get(StorageKey::host_private(slot))
            .await
            .ok()
            .flatten()
    }

    /// Records whether the host of slot `slot` (`0..=3`) connected from a
    /// private address. An unchanged value is not rewritten.
    pub async fn save_host_private(&mut self, slot: u8, private: bool) -> bool {
        if slot >= HOST_SLOTS {
            return false;
        }
        let key = StorageKey::host_private(slot);
        if let Ok(Some(stored)) = self.get::<bool>(key).await
            && stored == private
        {
            return true;
        }
        self.put(key, &private).await.is_ok()
    }

    // ----- Split peers ----------------------------------------------------

    /// The split peer address stored in `slot` (`0..=1`).
    /// Read or decode failures also yield `None`; use
    /// [`Store::try_load_peer`] to tell them apart from an empty slot.
    pub async fn load_peer(&mut self, slot: u8) -> Option<Address> {
        self.try_load_peer(slot).await.ok().flatten()
    }

    /// Strict [`Store::load_peer`]: `Ok(None)` only for an empty slot; flash
    /// or decode failures are `Err`.
    pub async fn try_load_peer(&mut self, slot: u8) -> Result<Option<Address>, StorageError> {
        if slot >= PEER_SLOTS {
            return Err(StorageError::InvalidSlot);
        }
        self.get(StorageKey::peer(slot)).await
    }

    /// Stores the split peer address for `slot`.
    pub async fn save_peer(&mut self, slot: u8, addr: Address) -> bool {
        if slot >= PEER_SLOTS {
            return false;
        }
        self.put(StorageKey::peer(slot), &addr).await.is_ok()
    }

    /// Deletes the split peer address in `slot`.
    pub async fn clear_peer(&mut self, slot: u8) -> bool {
        if slot >= PEER_SLOTS {
            return false;
        }
        self.remove(StorageKey::peer(slot)).await.is_ok()
    }

    // ----- Helpers --------------------------------------------------------

    async fn manifest(&mut self) -> Result<Option<Manifest>, StorageError> {
        match self
            .map
            .fetch_item::<&[u8]>(&mut self.data.0, &StorageKey::CONFIG_MANIFEST)
            .await?
        {
            Some(bytes) => Ok(postcard::from_bytes(bytes).ok()),
            None => Ok(None),
        }
    }

    /// `Ok(None)` only if `key` is absent; flash and decode errors are `Err`.
    async fn get<T: DeserializeOwned>(
        &mut self,
        key: StorageKey,
    ) -> Result<Option<T>, StorageError> {
        match self.map.fetch_item::<&[u8]>(&mut self.data.0, &key).await? {
            Some(bytes) => postcard::from_bytes(bytes)
                .map(Some)
                .map_err(|_| StorageError::Codec),
            None => Ok(None),
        }
    }

    async fn put<T: Serialize>(&mut self, key: StorageKey, value: &T) -> Result<(), StorageError> {
        let bytes: &[u8] =
            postcard::to_slice(value, &mut self.value).map_err(|_| StorageError::Codec)?;
        self.map.store_item(&mut self.data.0, &key, &bytes).await?;
        Ok(())
    }

    async fn remove(&mut self, key: StorageKey) -> Result<(), StorageError> {
        self.map.remove_item(&mut self.data.0, &key).await?;
        Ok(())
    }
}

/// CRC-32 of each low nibble: four steps of the reflected `0xEDB88320`
/// polynomial at once.
const CRC32_NIBBLE: [u32; 16] = {
    let mut table = [0; 16];
    let mut nibble = 0;
    while nibble < 16 {
        let mut crc = nibble as u32;
        let mut bit = 0;
        while bit < 4 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
            bit += 1;
        }
        table[nibble] = crc;
        nibble += 1;
    }
    table
};

/// CRC-32 (IEEE 802.3, reflected, init and xorout `0xFFFFFFFF`), a nibble
/// at a time. Changing it would make every stored config unreadable.
const fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    let mut i = 0;
    while i < bytes.len() {
        crc ^= bytes[i] as u32;
        crc = (crc >> 4) ^ CRC32_NIBBLE[(crc & 0xF) as usize];
        crc = (crc >> 4) ^ CRC32_NIBBLE[(crc & 0xF) as usize];
        i += 1;
    }
    !crc
}

// The standard check values of CRC-32/ISO-HDLC.
const _: () = {
    assert!(crc32(b"") == 0);
    assert!(crc32(b"123456789") == 0xCBF4_3926);
    assert!(crc32(b"The quick brown fox jumps over the lazy dog") == 0x414F_A339);
};
