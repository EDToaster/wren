//! Combo stage of the [`KeymapEngine`]: decides whether a key press becomes
//! part of a combo or passes through as itself.
//!
//! The stage keeps a short list of *pending* presses, the keys held back
//! because they could still complete a combo, and the set of *candidate*
//! combos that contain all of them. Each further press narrows the
//! candidates. The pending keys are resolved, either by firing a combo or by
//! passing the presses on, as soon as the outcome is certain.

use heapless::Vec;
use wren_protocol::{ComboDef, MAX_COMBO_KEYS, MAX_COMBOS};

use super::{COMBO_POSITION_BASE, EngineOutputs, KeyEvent, KeymapEngine};
use crate::config::DynamicConfig;

/// Combos that can be held at the same time. A combo that would exceed this
/// does not fire; its keys pass through as ordinary presses.
const MAX_ACTIVE_COMBOS: usize = 4;

/// Capacity of the replay list: the pending keys plus the key being handled.
const MAX_REPLAY: usize = MAX_COMBO_KEYS + 1;

const _: () = {
    // Candidates are a `u16` bit set with one bit per combo, and
    // `ActiveCombo::held` is a `u8` bit set with one bit per trigger key.
    assert!(MAX_COMBOS <= u16::BITS as usize);
    assert!(MAX_COMBO_KEYS <= u8::BITS as usize);
};

/// A key press held back by the combo stage.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct PendingKey {
    position: u8,
    time_ms: u64,
}

impl PendingKey {
    const fn press(self) -> KeyEvent {
        KeyEvent {
            position: self.position,
            pressed: true,
            time_ms: self.time_ms,
        }
    }
}

/// A combo that fired and still has at least one trigger key down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ActiveCombo {
    id: u8,
    /// Trigger keys as they were when the combo fired.
    keys: [u8; MAX_COMBO_KEYS],
    /// Bit `i` set: `keys[i]` is still physically down.
    held: u8,
    /// `true` until the combo's action is released, which happens when the
    /// first trigger key is released.
    pressed: bool,
}

/// State of the combo stage.
#[derive(Clone, Debug)]
pub(super) struct ComboState {
    /// Presses held back, oldest first.
    pending: Vec<PendingKey, MAX_COMBO_KEYS>,
    /// Bit `id` set: combo `id` contains every pending key and has not
    /// timed out.
    candidates: u16,
    /// A combo whose keys are all pending, kept while a longer candidate
    /// could still complete.
    fully_pressed: Option<u8>,
    /// When the earliest candidate times out.
    deadline_ms: Option<u64>,
    active: Vec<ActiveCombo, MAX_ACTIVE_COMBOS>,
}

impl ComboState {
    pub(super) const fn new() -> Self {
        Self {
            pending: Vec::new(),
            candidates: 0,
            fully_pressed: None,
            deadline_ms: None,
            active: Vec::new(),
        }
    }

    pub(super) const fn deadline_ms(&self) -> Option<u64> {
        self.deadline_ms
    }

    pub(super) fn is_idle(&self) -> bool {
        self.pending.is_empty() && self.active.is_empty()
    }

    fn is_active(&self, id: u8) -> bool {
        self.active.iter().any(|combo| combo.id == id)
    }
}

/// Iterates the combo ids in a candidate bit set together with their
/// definitions.
fn candidates(set: u16, config: &DynamicConfig) -> impl Iterator<Item = (u8, &ComboDef)> {
    config
        .combos
        .iter()
        .enumerate()
        .filter(move |(id, _)| set >> id & 1 == 1)
        .map(|(id, combo)| (id as u8, combo))
}

impl KeymapEngine {
    /// Handles the press of physical key `position`.
    pub(super) fn combo_press(
        &mut self,
        position: u8,
        time_ms: u64,
        config: &DynamicConfig,
        out: &mut EngineOutputs,
    ) {
        let mut replay: Vec<PendingKey, MAX_REPLAY> = Vec::new();
        let _ = replay.push(PendingKey { position, time_ms });
        self.combo_replay(replay, config, out);
    }

    /// Handles the release of physical key `position`.
    pub(super) fn combo_release(
        &mut self,
        position: u8,
        time_ms: u64,
        config: &DynamicConfig,
        out: &mut EngineOutputs,
    ) {
        if !self.combos.pending.is_empty() && self.shapes_later_keys(position) {
            // The pending keys were pressed under this modifier or layer, so
            // they must take effect before it goes away.
            let leftovers = self.combo_resolve(config, out);
            for key in leftovers {
                self.feed(key.press(), config, out);
            }
        }

        // A pending key was released before its combo completed: settle the
        // pending keys first. Every pass moves at least one key out of the
        // stage, so this ends.
        for _ in 0..MAX_REPLAY {
            if !self.combos.pending.iter().any(|k| k.position == position) {
                break;
            }
            let leftovers = self.combo_resolve(config, out);
            self.combo_replay(leftovers, config, out);
        }

        let active = &mut self.combos.active;
        let trigger = active.iter_mut().enumerate().find_map(|(slot, combo)| {
            let key = combo.keys.iter().position(|key| *key == position)?;
            (combo.held >> key & 1 == 1).then_some((slot, key, combo))
        });
        let Some((slot, key, combo)) = trigger else {
            // An ordinary key.
            let event = KeyEvent {
                position,
                pressed: false,
                time_ms,
            };
            self.feed(event, config, out);
            return;
        };

        // A trigger key of a fired combo: its own release is swallowed, and
        // the first one releases the combo's action.
        combo.held &= !(1 << key);
        let release = core::mem::take(&mut combo.pressed).then_some(KeyEvent {
            position: COMBO_POSITION_BASE + combo.id,
            pressed: false,
            time_ms,
        });
        if combo.held == 0 {
            active.swap_remove(slot);
        }
        if let Some(release) = release {
            self.feed(release, config, out);
        }
    }

    /// Handles the combo timer firing at `now_ms`.
    pub(super) fn combo_timeout(
        &mut self,
        now_ms: u64,
        config: &DynamicConfig,
        out: &mut EngineOutputs,
    ) {
        let Some(first) = self.combos.pending.first().copied() else {
            self.combos.deadline_ms = None;
            return;
        };
        let alive = candidates(self.combos.candidates, config)
            .filter(|(_, combo)| timeout_at(first, combo) > now_ms)
            .fold(0, |set, (id, _)| set | 1 << id);
        self.combos.candidates = alive;
        // Nothing left to wait for once no candidate remains, or the only
        // one remaining is already fully pressed.
        let complete = self.combos.fully_pressed.map_or(0, |id| 1 << id);
        if alive & !complete == 0 {
            let leftovers = self.combo_resolve(config, out);
            self.combo_replay(leftovers, config, out);
        } else {
            self.combo_update_deadline(config);
        }
    }

    /// Runs key presses through the combo stage in order. A press that
    /// breaks the pending combo attempt resolves it, and the pending keys
    /// that were not consumed are retried ahead of that press.
    fn combo_replay(
        &mut self,
        mut replay: Vec<PendingKey, MAX_REPLAY>,
        config: &DynamicConfig,
        out: &mut EngineOutputs,
    ) {
        // `replay` is processed front to back; it is tiny, so `remove(0)`
        // costs nothing.
        while !replay.is_empty() {
            let key = replay.remove(0);
            let narrowed = self.combo_candidates_with(key, config);

            if narrowed == 0 {
                if self.combos.pending.is_empty() {
                    // Not a combo key at all: no delay.
                    self.feed(key.press(), config, out);
                    continue;
                }
                // `key` fits no candidate: settle what is pending, then try
                // the leftovers and `key` again from a clean slate.
                let leftovers = self.combo_resolve(config, out);
                let _ = replay.insert(0, key);
                for leftover in leftovers.iter().rev() {
                    // Cannot overflow: the stage never holds more than
                    // `MAX_COMBO_KEYS` keys besides the one being handled.
                    let _ = replay.insert(0, *leftover);
                }
                continue;
            }

            // Cannot overflow: a candidate has more keys than are pending.
            let _ = self.combos.pending.push(key);
            self.combos.candidates = narrowed;
            let pending = self.combos.pending.len();
            let complete = candidates(narrowed, config)
                .find(|(_, combo)| combo.keys.len() == pending)
                .map(|(id, _)| id);
            if let Some(id) = complete {
                self.combos.fully_pressed = Some(id);
                if narrowed == 1 << id {
                    // No longer combo can still complete: fire right away.
                    // Keys are only left over if the combo could not fire;
                    // they then pass through as themselves.
                    for leftover in self.combo_resolve(config, out) {
                        self.feed(leftover.press(), config, out);
                    }
                    continue;
                }
            }
            self.combo_update_deadline(config);
        }
    }

    /// The candidate set after `key` joins the pending keys: the combos
    /// that contain `key` and every pending key and can still complete in
    /// time. 0 means `key` cannot join.
    fn combo_candidates_with(&self, key: PendingKey, config: &DynamicConfig) -> u16 {
        let pending = &self.combos.pending;
        let layer_bit = 1u8 << self.highest_active_layer();
        let first = pending.first().copied().unwrap_or(key);
        let set = if pending.is_empty() {
            u16::MAX
        } else {
            self.combos.candidates
        };

        candidates(set, config)
            .filter(|(id, combo)| {
                combo.enabled
                    && combo.keys.len() >= ComboDef::MIN_KEYS
                    && combo.keys.len() > pending.len()
                    && combo.layer_mask & layer_bit != 0
                    && combo.keys.contains(&key.position)
                    && pending.iter().all(|k| combo.keys.contains(&k.position))
                    && key.time_ms < timeout_at(first, combo)
                    && !self.combos.is_active(*id)
            })
            .fold(0, |set, (id, _)| set | 1 << id)
    }

    /// Settles the pending keys and returns the ones that were neither
    /// consumed by a combo nor passed on; the caller replays them.
    ///
    /// - If a combo is fully pressed it fires, consuming its keys.
    /// - Otherwise the oldest pending key passes through as itself.
    fn combo_resolve(
        &mut self,
        config: &DynamicConfig,
        out: &mut EngineOutputs,
    ) -> Vec<PendingKey, MAX_REPLAY> {
        let pending = core::mem::take(&mut self.combos.pending);
        let fully_pressed = self.combos.fully_pressed.take();
        self.combos.candidates = 0;
        self.combos.deadline_ms = None;

        let consumed = fully_pressed
            .and_then(|id| Some((id, config.combos.get(usize::from(id))?.keys.len())))
            .filter(|(_, len)| *len <= pending.len())
            .and_then(|(id, len)| {
                self.combo_fire(id, &pending[..len], config, out)
                    .then_some(len)
            });

        let consumed = consumed.unwrap_or_else(|| {
            if let Some(first) = pending.first() {
                self.feed(first.press(), config, out);
            }
            1
        });
        pending.iter().skip(consumed).copied().collect()
    }

    /// Presses the action of combo `id`, triggered by `keys`. Returns
    /// `false`, without doing anything, if no more combos can be held.
    fn combo_fire(
        &mut self,
        id: u8,
        keys: &[PendingKey],
        config: &DynamicConfig,
        out: &mut EngineOutputs,
    ) -> bool {
        let Some(first) = keys.first() else {
            return false;
        };
        let mut positions = [0; MAX_COMBO_KEYS];
        for (slot, key) in positions.iter_mut().zip(keys) {
            *slot = key.position;
        }
        let combo = ActiveCombo {
            id,
            keys: positions,
            held: (1u8 << keys.len()) - 1,
            pressed: true,
        };
        if self.combos.active.push(combo).is_err() {
            return false;
        }
        let press = KeyEvent {
            position: COMBO_POSITION_BASE + id,
            pressed: true,
            time_ms: first.time_ms,
        };
        self.feed(press, config, out);
        true
    }

    /// Recomputes when the earliest candidate times out.
    fn combo_update_deadline(&mut self, config: &DynamicConfig) {
        let combos = &mut self.combos;
        combos.deadline_ms = combos.pending.first().and_then(|first| {
            candidates(combos.candidates, config)
                .map(|(_, combo)| timeout_at(*first, combo))
                .min()
        });
    }
}

/// When `combo` stops being a candidate, given the first pending key.
fn timeout_at(first: PendingKey, combo: &ComboDef) -> u64 {
    first.time_ms.saturating_add(u64::from(combo.timeout_ms))
}
