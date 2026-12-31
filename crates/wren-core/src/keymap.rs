//! [`KeymapEngine`]: turns debounced key events into HID reports.
//!
//! The engine is a deterministic, tickless state machine. The firmware calls
//! [`KeymapEngine::handle_key_event`] for every debounced press and release
//! and [`KeymapEngine::tick`] once the time returned by
//! [`KeymapEngine::next_deadline_ms`] is reached. While that is `None` the
//! engine needs no timer at all.
//!
//! A key event flows through three stages:
//!
//! 1. **Combos** hold back presses of keys that could still complete an
//!    enabled combo, then either emit the combo's action or pass the presses
//!    on in their original order.
//! 2. **Hold-taps** hold back every event that follows an undecided hold-tap
//!    until it resolves as hold or tap, then replay them in order.
//! 3. **Actions** are looked up on the layer stack and applied: keys and
//!    modifiers update the [`HidReport`], layer keys change the layer stack,
//!    system keys queue a [`SystemEvent`].
//!
//! Events keep their original timestamp through every stage, so time spent
//! buffered never distorts a later timing decision.
//!
//! # Keys and modifiers
//!
//! The [`HidReport`] is always derived from the set of keys currently held,
//! so nothing can leak:
//!
//! - A modifier key, and the modifiers of a hold-tap's hold side, are held
//!   for as long as that key is.
//! - The modifier chord of a non-modifier key, such as the shift of
//!   `LS(N9)` or of a shifted consumer key, is only sent while that key is
//!   the most recently pressed keyboard or consumer key still held.
//!   Releasing it, or pressing another key, drops the chord.
//! - Pressing a key whose usage is already down for the most recent key
//!   with that code but under a different chord, such as `=` while `+` is
//!   held, first sends a report without the usage, so the host sees a new
//!   key-down with the new modifiers. With the same chord the usage simply
//!   stays down until both keys are up.
//!
//! # Reports
//!
//! Each [`HidReport`] is a snapshot of the keyboard report (modifiers and
//! six key slots), the overflow bitmap and the consumer usage:
//!
//! - A newly pressed key takes the first free slot of the six. If none is
//!   free it goes to the overflow bitmap, so any number of keys can be held.
//!   With six keys or fewer the overflow bitmap stays empty.
//! - A key stays where the host first saw it until it is released, even if
//!   a slot frees up, because moving it could look like a release and a
//!   press. The six slots stay packed, oldest key first, and a usage is
//!   never in both places.
//! - A usage above `0x67` does not fit in the bitmap: it waits until a slot
//!   is free, then takes it before any newer key.
//! - Two held keys with the same usage are reported once.
//!
//! # Layers
//!
//! Layer 0 is always active. A press takes the action of the highest active
//! layer that is not [`Action::Transparent`] at that position. The engine
//! remembers what each press did, so a release always undoes exactly that,
//! even if the layer stack or the config changed in between.
//!
//! # Hold-taps
//!
//! [`Action::HoldTap`] and [`Action::LayerTap`] follow the ZMK hold-tap
//! behavior, using the [`HoldTapProfile`] they reference. In order:
//!
//! 1. **`require_prior_idle_ms`**: pressed less than this long after the
//!    press of a non-modifier key, it is a tap immediately.
//! 2. **`quick_tap_ms`**: pressed less than this long after the press that
//!    started its own previous tap, it is a tap immediately and repeats
//!    while held.
//! 3. Otherwise it is undecided and later events are held back until:
//!    - it is released: **tap**;
//!    - `tapping_term_ms` elapses: **hold**;
//!    - another key interrupts it: **hold**, depending on the flavor:
//!      [`HoldPreferred`](HoldTapFlavor::HoldPreferred) on that key's press,
//!      [`Balanced`](HoldTapFlavor::Balanced) on that key's release,
//!      [`TapPreferred`](HoldTapFlavor::TapPreferred) never.
//!
//! **Bilateral rule.** When `hold_trigger_mask` is not 0, a hold decision
//! (by interrupt or by `tapping_term_ms`) becomes a **tap** if the *tested
//! key* is not in the mask, that is, if it is on the same hand. The tested
//! key is the first other key pressed after the hold-tap, or with
//! `hold_trigger_on_release` the first such key to be released; an interrupt
//! then also waits for that release. As long as there is no tested key the
//! rule does not apply, so one-handed shortcuts remain possible: hold the
//! key past `tapping_term_ms` and then press the other key, or with
//! `hold_trigger_on_release` keep both keys down past `tapping_term_ms`.
//! A combo is on the hand of its trigger keys; one with trigger keys on
//! both hands counts as the other hand for either side.
//!
//! While a hold-tap is undecided, the release of a key that was already
//! down before it passes straight through, unless that key holds a modifier
//! or a layer: then the release keeps its place in the queue so the
//! modifier or layer still applies to the keys typed before it.
//!
//! If a key pressed before the tapping term ends is still held back by the
//! combo stage, the tapping term waits for it, at most until the combo
//! times out, so the hold-tap sees the press as if there were no combo.
//!
//! # Combos
//!
//! See [`ComboDef`](wren_protocol::ComboDef). A press of a key that belongs
//! to an enabled combo for the highest active layer, as the keys are
//! physically held (a layer whose release waits behind a hold-tap no longer
//! counts), is held back for up to
//! `timeout_ms`. If every key of the combo is pressed in that window, the
//! combo's action is pressed in their place; it is released when the first
//! of its keys is released. Otherwise the held-back presses pass through in
//! their original order: on timeout, on the release of one of them, on a
//! release that could change what they do (so that they still take effect
//! before it), or as soon as a key that fits no candidate combo is pressed.
//! Such a release is that of a modifier or a layer, held by a key or a
//! combo, or of a key whose press has not been applied yet, such as an
//! undecided hold-tap. A combo fires with its action as it was when all of
//! its keys were pressed, even if its slot is edited before it is applied.

mod combo;
mod held;
mod report;

#[cfg(test)]
mod tests;

use heapless::Vec;
use wren_protocol::{
    Action, HoldTapFlavor, HoldTapProfile, KeyCode, MAX_COMBOS, MAX_KEYS, MAX_LAYERS, Modifiers,
};

use crate::config::DynamicConfig;
use combo::ComboState;
use held::{HeldSlots, bits};

pub use report::{
    BOOT_REPORT_KEYS, EngineOutputs, HidReport, MAX_OUTPUT_REPORTS, MAX_SYSTEM_EVENTS, ReportKind,
    ReportsEnabled, SystemEvent,
};

/// Most key events held back behind one undecided hold-tap.
///
/// If the buffer fills up, the hold-tap is resolved as a hold so the events
/// can drain. Sixteen events are eight full key strokes within one tapping
/// term, which is beyond human typing.
pub const MAX_CAPTURED_EVENTS: usize = 16;

/// First virtual key position; position `COMBO_POSITION_BASE + id` is the
/// key "pressed" by combo `id`.
const COMBO_POSITION_BASE: u8 = MAX_KEYS as u8;

/// Physical positions plus one virtual position per combo.
const SLOT_COUNT: usize = MAX_KEYS + MAX_COMBOS;

/// Upper bound on timer steps per call; every step makes progress, so this
/// is only a guard against an endless loop.
const TIMER_STEP_LIMIT: usize = 64;

const _: () = {
    // Physical key state is tracked in a `u64`, positions are `u8`.
    assert!(MAX_KEYS <= u64::BITS as usize);
    assert!(SLOT_COUNT <= u8::MAX as usize);
};

/// A press or release travelling through the engine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct KeyEvent {
    /// Physical key position, or a virtual combo position.
    position: u8,
    pressed: bool,
    /// When the key physically changed state.
    time_ms: u64,
    /// Bit `i` set: physical key `i` caused this event. A combo stands for
    /// all of its trigger keys, which decides what hand it is on.
    keys: u64,
    /// The action of a combo press, fixed when the combo fired so that a
    /// config change cannot alter a combo that was already matched.
    action: Option<Action>,
}

impl KeyEvent {
    /// The press or release of physical key `position`.
    const fn physical(position: u8, pressed: bool, time_ms: u64) -> Self {
        Self {
            position,
            pressed,
            time_ms,
            keys: 1 << position,
            action: None,
        }
    }
}

/// What a held position is currently doing, and so what its release undoes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Held {
    /// Not pressed, or pressed with nothing to undo.
    Nothing,
    /// Holding a key or modifier.
    Key {
        code: KeyCode,
        mods: Modifiers,
        /// Press sequence number; orders keys in the report.
        order: u32,
    },
    /// Holding a layer active.
    Layer(u8),
}

/// The hold side of a hold-tap.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HoldBinding {
    Key { code: KeyCode, mods: Modifiers },
    Layer(u8),
}

/// A pressed hold-tap that has not resolved yet.
#[derive(Clone, Copy, Debug)]
struct Undecided {
    position: u8,
    press_time_ms: u64,
    /// Profile as it was when the key was pressed.
    profile: HoldTapProfile,
    hold: HoldBinding,
    tap_code: KeyCode,
    tap_mods: Modifiers,
    /// Physical keys of the event tested against `hold_trigger_mask`; see
    /// the module docs.
    first_other: Option<u64>,
}

impl Undecided {
    fn deadline_ms(&self) -> u64 {
        self.press_time_ms
            .saturating_add(u64::from(self.profile.tapping_term_ms))
    }

    /// Feeds the press or release of another key that was pressed after this
    /// hold-tap, and returns the decision it causes, if any.
    fn interrupt(&mut self, event: &KeyEvent) -> Option<Decision> {
        let profile = &self.profile;
        let positional = profile.hold_trigger_mask != 0;

        if self.first_other.is_none() && profile.hold_trigger_on_release != event.pressed {
            self.first_other = Some(event.keys);
        }

        let interrupts = match profile.flavor {
            // With the positional rule evaluated on release, the position is
            // only known at the first release, so the decision waits for it.
            HoldTapFlavor::HoldPreferred => {
                event.pressed || (positional && profile.hold_trigger_on_release)
            }
            HoldTapFlavor::Balanced => !event.pressed,
            HoldTapFlavor::TapPreferred => false,
        };
        if !interrupts {
            return None;
        }
        if !positional {
            return Some(Decision::Hold);
        }
        // With the rule evaluated on release, nothing can be decided before
        // the first release.
        self.first_other?;
        Some(self.positional(Decision::Hold))
    }

    /// The decision when `tapping_term_ms` runs out.
    fn timeout(&self) -> Decision {
        self.positional(Decision::Hold)
    }

    /// Applies the bilateral rule to a hold decision: a hold becomes a tap
    /// if the key tested against `hold_trigger_mask` is known and is not in
    /// the mask.
    fn positional(&self, decision: Decision) -> Decision {
        let mask = self.profile.hold_trigger_mask;
        match self.first_other {
            // A combo with a trigger key on each hand is on the other hand
            // for either side.
            Some(keys) if mask != 0 && keys & mask == 0 => Decision::Tap,
            _ => decision,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Decision {
    Tap,
    Hold,
}

/// The keymap and behavior state machine. See the [module documentation](self).
#[derive(Clone, Debug)]
pub struct KeymapEngine {
    /// Bit `i` set: physical key `i` is down.
    down: u64,
    held: HeldSlots,
    /// Layers switched on by [`Action::ToggleLayer`] or
    /// [`KeymapEngine::lock_layer`].
    toggled_layers: u8,
    /// Active layers: bit 0, the locked layer, toggled layers and held
    /// momentary layers.
    layer_mask: u8,
    press_order: u32,
    undecided: Option<Undecided>,
    /// Events that followed the undecided hold-tap, oldest first.
    captured: Vec<KeyEvent, MAX_CAPTURED_EVENTS>,
    /// How many `captured` events the undecided hold-tap has already seen.
    observed: usize,
    /// Press time of the last non-modifier key or hold-tap tap.
    last_tap_ms: Option<u64>,
    /// Position of the hold-tap whose tap set `last_tap_ms`, if it was one.
    last_tap_position: Option<u8>,
    combos: ComboState,
    /// Last report handed to the firmware.
    report: HidReport,
    /// Bit `i` set: physical key `i` was let go by
    /// [`KeymapEngine::leave_host`] and is ignored until it is seen released.
    left_behind: u64,
    /// Bit `i` set: physical key `i` was let go by
    /// [`KeymapEngine::drop_key`] and not seen since, so it may still be
    /// held.
    lost: u64,
    /// Bit `i` set: physical key `i` has held a layer since before the last
    /// [`KeymapEngine::leave_host`].
    carried: u64,
    /// Bit `i` set: physical key `i` held the key or modifier `away[i]` when
    /// [`KeymapEngine::step_away`] ran. Only those still left behind count:
    /// the others have been seen released since.
    noted: u64,
    away: [Held; MAX_KEYS],
}

impl Default for KeymapEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl KeymapEngine {
    /// An engine with no key held and only layer 0 active.
    pub const fn new() -> Self {
        Self {
            down: 0,
            held: HeldSlots::EMPTY,
            toggled_layers: 0,
            layer_mask: 1,
            press_order: 0,
            undecided: None,
            captured: Vec::new(),
            observed: 0,
            last_tap_ms: None,
            last_tap_position: None,
            combos: ComboState::new(),
            report: HidReport::EMPTY,
            left_behind: 0,
            lost: 0,
            carried: 0,
            noted: 0,
            away: [Held::Nothing; MAX_KEYS],
        }
    }

    /// Feeds one debounced key event.
    ///
    /// `key_index` is the logical key position (see
    /// [`CorneMatrixMap`](crate::CorneMatrixMap)). Events for positions at or
    /// above `config.key_count`, a press of a key that is already down and a
    /// release of a key that is not down are ignored.
    ///
    /// Timers that are due at `now_ms` run first, so calling
    /// [`KeymapEngine::tick`] beforehand is not required.
    pub fn handle_key_event(
        &mut self,
        key_index: u8,
        pressed: bool,
        now_ms: u64,
        config: &DynamicConfig,
    ) -> EngineOutputs {
        let mut out = EngineOutputs::new();
        self.run_timers(now_ms, config, &mut out);

        let known = key_index < config.key_count && usize::from(key_index) < MAX_KEYS;
        if known {
            self.lost &= !(1 << key_index);
            if !pressed {
                self.carried &= !(1 << key_index);
            }
        }
        if known && self.left_behind >> key_index & 1 == 1 {
            if !pressed {
                self.left_behind &= !(1 << key_index);
            }
        } else if known && self.is_down(key_index) != pressed {
            self.down ^= 1 << key_index;
            if pressed {
                self.combo_press(key_index, now_ms, config, &mut out);
            } else {
                self.combo_release(key_index, now_ms, config, &mut out);
            }
            self.run_timers(now_ms, config, &mut out);
        }

        out.active_layer_mask = self.layer_mask;
        out
    }

    /// Runs every timer that is due at `now_ms`: hold-tap tapping terms and
    /// combo timeouts.
    ///
    /// Only needs to be called once [`KeymapEngine::next_deadline_ms`] is
    /// reached. Calling it early or more often is harmless.
    pub fn tick(&mut self, now_ms: u64, config: &DynamicConfig) -> EngineOutputs {
        let mut out = EngineOutputs::new();
        self.run_timers(now_ms, config, &mut out);
        out.active_layer_mask = self.layer_mask;
        out
    }

    /// When [`KeymapEngine::tick`] must be called next, or `None` if the
    /// engine is not waiting on a timer.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        let hold_tap = self.hold_tap_deadline_ms();
        match (hold_tap, self.combos.deadline_ms()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Active layers; bit `L` set means layer `L` is active. Bit 0 is always
    /// set.
    pub const fn active_layer_mask(&self) -> u8 {
        self.layer_mask
    }

    /// Leaves `layer` as the only toggled layer, or none for 0, so the
    /// result is the same however the layers were switched before. A key
    /// that toggles it switches it off again. Held momentary layers stay
    /// active on top as usual, and keys already down keep their action: a
    /// release undoes what its press did. Indices of [`MAX_LAYERS`] and above
    /// are ignored.
    pub fn lock_layer(&mut self, layer: u8) {
        if usize::from(layer) < MAX_LAYERS {
            self.toggled_layers = (1u8 << layer) & !1;
            self.update_layers();
        }
    }

    /// The highest toggled layer, whether by key or by
    /// [`KeymapEngine::lock_layer`], or 0 for none.
    pub const fn locked_layer(&self) -> u8 {
        (u8::BITS - 1 - (self.toggled_layers | 1).leading_zeros()) as u8
    }

    /// Lets go of every key for a switch to another computer. Returns the
    /// empty report for the computer left, if it had anything down.
    ///
    /// Keys holding a layer, alone or as a combo, stay down: the layer that
    /// led to the switch must not drop under the finger. Every other key
    /// down is let go, and with them the keys whose link dropped
    /// ([`KeymapEngine::drop_key`]). They stay up, their presses ignored,
    /// until they are seen released, so nothing held reaches the next
    /// computer, not even when a split half that reconnects repeats its held
    /// keys as presses. What is
    /// still undecided, a hold-tap and the keys behind it or a combo not yet
    /// complete, is dropped without typing anything.
    pub fn leave_host(&mut self) -> Option<HidReport> {
        self.noted = 0;
        self.let_go()
    }

    /// [`KeymapEngine::leave_host`] for a computer that may come back, as
    /// when nothing is connected for a while. Notes what the keys down
    /// held, for [`KeymapEngine::step_back`].
    pub fn step_away(&mut self) -> Option<HidReport> {
        self.away.copy_from_slice(self.held.physical());
        self.noted = self.held.physical_key_positions() & self.down;
        self.let_go()
    }

    /// The computer [`KeymapEngine::step_away`] left is back: the keys it
    /// noted that are still held hold their key or modifier again, without
    /// being pressed again. A hold-tap still undecided when the computer
    /// left, and a key held by a combo, stay up until released.
    pub fn step_back(&mut self) {
        let keys = core::mem::take(&mut self.noted) & self.left_behind;
        for position in bits(keys.into()).filter(|position| *position < MAX_KEYS) {
            self.held.set(position, self.away[position]);
        }
        self.left_behind &= !keys;
        self.down |= keys;
        // The computer that is back still has the report it was left with;
        // only the engine's record of it is brought up to date here.
        let _ = self.refresh_report();
    }

    /// The computer [`KeymapEngine::step_away`] left will not come back.
    pub const fn forget_away(&mut self) {
        self.noted = 0;
    }

    fn let_go(&mut self) -> Option<HidReport> {
        self.undecided = None;
        self.captured.clear();
        self.observed = 0;
        let held = &self.held;
        let mut kept = self.combos.keep_layer_combos(|id| {
            matches!(
                held.get(usize::from(COMBO_POSITION_BASE + id)),
                Some(Held::Layer(_))
            )
        });
        // Every key or modifier is let go. Of the layers, only those still
        // held by a key down or a combo kept stay; a layer whose release was
        // dropped above is let go here.
        let occupied = self.held.key_positions() | self.held.layer_positions();
        for position in bits(occupied) {
            let owner = matches!(self.held.get(position), Some(Held::Layer(_)))
                && match position.checked_sub(MAX_KEYS) {
                    None => self.down >> position & 1 == 1,
                    Some(id) => self.combos.is_active(id as u8),
                };
            if !owner {
                self.held.set(position, Held::Nothing);
            } else if position < MAX_KEYS {
                kept |= 1 << position;
            }
        }
        self.left_behind |= self.down & !kept | self.lost;
        self.lost = 0;
        self.down &= kept;
        self.carried = self.down;
        self.update_layers();
        self.refresh_report()
    }

    /// Notes that the physical keys in `keys` are up, as a split half
    /// reports with its whole state: a key [`KeymapEngine::leave_host`] let
    /// go is taken again on its next press, even if its release was lost
    /// with the link.
    pub fn keys_up(&mut self, keys: u64) {
        self.left_behind &= !keys;
        self.lost &= !keys;
        self.carried &= !keys;
    }

    /// Releases physical key `key_index`, if it is down, because the link
    /// that carried it dropped while it may still be held.
    ///
    /// The release is an ordinary one, but the key is remembered: if it is
    /// still held when the link returns, its repeated press takes it again,
    /// unless [`KeymapEngine::leave_host`] ran in between. Then it stays
    /// let go like the keys held at the switch, so that nothing held for one
    /// computer reaches the next. A key [`KeymapEngine::step_away`] let go
    /// stays let go, and is no longer held again by
    /// [`KeymapEngine::step_back`]. A key that kept its layer through a
    /// change of computer stays up too: pressed again, it could type.
    pub fn drop_key(
        &mut self,
        key_index: u8,
        now_ms: u64,
        config: &DynamicConfig,
    ) -> EngineOutputs {
        let bit = 1u64.checked_shl(key_index.into()).unwrap_or(0);
        if self.noted & self.left_behind & bit != 0 {
            // Its half may let go of it while away, and could not say so.
            self.noted &= !bit;
            return EngineOutputs::new();
        }
        if self.down & bit == 0 {
            // Already let go, perhaps by a switch that dropping another key
            // of the half set off. This is no release.
            return EngineOutputs::new();
        }
        let carried = self.carried & bit != 0;
        let out = self.handle_key_event(key_index, false, now_ms, config);
        if carried {
            self.left_behind |= bit;
        } else {
            self.lost |= bit;
        }
        out
    }

    /// Index of the highest active layer.
    pub const fn highest_active_layer(&self) -> u8 {
        // Bit 0 is always set, so `leading_zeros` is at most 7.
        (u8::BITS - 1 - self.layer_mask.leading_zeros()) as u8
    }

    /// The report the host currently has: the last one returned in an
    /// [`EngineOutputs`].
    pub const fn current_report(&self) -> HidReport {
        self.report
    }

    /// Physical keys currently down; bit `i` set means key position `i` is
    /// down.
    ///
    /// When the split link drops, feed [`KeymapEngine::drop_key`] every
    /// peripheral key in this mask so none of them stays stuck. It includes
    /// the keys [`KeymapEngine::step_back`] would hold again.
    pub const fn pressed_keys(&self) -> u64 {
        self.down | self.noted & self.left_behind
    }

    /// `true` if no key is down and nothing is buffered or waiting on a
    /// timer. Toggled layers may still be active.
    pub fn is_idle(&self) -> bool {
        self.down == 0
            && self.undecided.is_none()
            && self.captured.is_empty()
            && self.combos.is_idle()
            && self.report.is_empty()
    }

    /// Releases every key and returns to the power-on state, including
    /// toggled and locked layers. Returns an empty report if the host still had
    /// something pressed.
    pub fn reset(&mut self) -> EngineOutputs {
        let mut out = EngineOutputs::new();
        let had_keys = !self.report.is_empty();
        // Field by field rather than `*self = Self::new()`, which builds the
        // whole engine on the stack first. Naming every field makes a new
        // one a compile error here until it is reset too.
        let Self {
            down,
            held,
            toggled_layers,
            layer_mask,
            press_order,
            undecided,
            captured,
            observed,
            last_tap_ms,
            last_tap_position,
            combos,
            report,
            left_behind,
            lost,
            carried,
            noted,
            away,
        } = self;
        *down = 0;
        held.clear();
        *toggled_layers = 0;
        *layer_mask = 1;
        *press_order = 0;
        *undecided = None;
        captured.clear();
        *observed = 0;
        *last_tap_ms = None;
        *last_tap_position = None;
        combos.reset();
        *report = HidReport::EMPTY;
        *left_behind = 0;
        *lost = 0;
        *carried = 0;
        *noted = 0;
        away.fill(Held::Nothing);
        if had_keys {
            out.push_report(HidReport::EMPTY);
        }
        out
    }

    const fn is_down(&self, key_index: u8) -> bool {
        self.down >> key_index & 1 == 1
    }

    /// When the undecided hold-tap's tapping term ends, unless the combo
    /// stage still holds back a press made before that: the hold-tap must
    /// see the press first, so its timeout waits until the combo stage lets
    /// go, at the latest at the combo timeout.
    fn hold_tap_deadline_ms(&self) -> Option<u64> {
        let deadline = self.undecided.as_ref()?.deadline_ms();
        let waits = self.combos.deadline_ms().is_some()
            && self
                .combos
                .first_pending_ms()
                .is_some_and(|pressed| pressed < deadline);
        (!waits).then_some(deadline)
    }

    /// Processes timers due at `now_ms` in deadline order.
    fn run_timers(&mut self, now_ms: u64, config: &DynamicConfig, out: &mut EngineOutputs) {
        for _ in 0..TIMER_STEP_LIMIT {
            let due = |deadline: &u64| *deadline <= now_ms;
            let hold_tap = self.hold_tap_deadline_ms().filter(due);
            let combo = self.combos.deadline_ms().filter(due);
            match (hold_tap, combo) {
                (None, None) => return,
                (Some(hold_tap), Some(combo)) if hold_tap < combo => {
                    self.decide_timeout(config, out);
                }
                (_, Some(_)) => self.combo_timeout(now_ms, config, out),
                (Some(_), None) => self.decide_timeout(config, out),
            }
        }
    }

    /// Entry of the hold-tap stage: queues `event` behind the undecided
    /// hold-tap, or applies it right away if there is none.
    fn feed(&mut self, event: KeyEvent, config: &DynamicConfig, out: &mut EngineOutputs) {
        if self.captured.is_full() {
            // Draining always frees at least one slot: `captured` is only
            // non-empty behind an undecided hold-tap, and resolving it
            // applies at least the oldest captured event.
            self.decide(Decision::Hold, config, out);
        }
        if self.captured.push(event).is_ok() {
            self.pump(config, out);
        }
    }

    /// Advances the hold-tap stage as far as it can go: shows new captured
    /// events to the undecided hold-tap, and applies captured events in
    /// order whenever no hold-tap is undecided.
    fn pump(&mut self, config: &DynamicConfig, out: &mut EngineOutputs) {
        loop {
            let undecided = self.undecided.as_ref().map(|hold_tap| {
                (
                    hold_tap.position,
                    hold_tap.deadline_ms(),
                    hold_tap.timeout(),
                )
            });
            let Some((hold_tap_position, deadline_ms, timeout)) = undecided else {
                if self.captured.is_empty() {
                    return;
                }
                let event = self.captured.remove(0);
                self.dispatch(event, config, out);
                continue;
            };
            let Some(event) = self.captured.get(self.observed).copied() else {
                return;
            };

            // Release of a key that was down before the hold-tap.
            let earlier_key_up = !event.pressed
                && event.position != hold_tap_position
                && !self.pressed_after_hold_tap(event.position);
            // While the tapping term waits for a press still in the combo
            // stage, a release that changes nothing passes through without
            // ending the term before that press is seen.
            let passes_waiting_term = earlier_key_up
                && !self.shapes_later_keys(event.position)
                && self.hold_tap_deadline_ms().is_none();

            if event.time_ms >= deadline_ms && !passes_waiting_term {
                // The tapping term ran out before this event happened.
                self.resolve(timeout, out);
            } else if event.position == hold_tap_position {
                // Its own release. The release stays queued behind the keys
                // typed before it.
                self.resolve(Decision::Tap, out);
            } else if earlier_key_up {
                if self.shapes_later_keys(event.position) {
                    self.observed += 1;
                } else {
                    self.captured.remove(self.observed);
                    self.dispatch(event, config, out);
                }
            } else {
                self.observed += 1;
                let decision = self
                    .undecided
                    .as_mut()
                    .and_then(|hold_tap| hold_tap.interrupt(&event));
                if let Some(decision) = decision {
                    self.resolve(decision, out);
                }
            }
        }
    }

    /// `true` if the press of `position` is queued among the events the
    /// undecided hold-tap has already seen.
    fn pressed_after_hold_tap(&self, position: u8) -> bool {
        self.captured
            .iter()
            .take(self.observed)
            .any(|event| event.pressed && event.position == position)
    }

    /// `true` if `position` is holding a modifier: a modifier key, or a
    /// chord of modifiers without a key.
    fn holds_modifier(&self, position: u8) -> bool {
        match self.held.get(usize::from(position)) {
            Some(Held::Key { code, mods, .. }) => {
                code.is_modifier() || (code.is_none() && !mods.is_empty())
            }
            _ => false,
        }
    }

    /// `true` if `position` is holding a modifier or a layer, so releasing
    /// it changes what later key presses do.
    fn shapes_later_keys(&self, position: u8) -> bool {
        self.holds_modifier(position)
            || matches!(self.held.get(usize::from(position)), Some(Held::Layer(_)))
    }

    /// Resolves the undecided hold-tap because its tapping term ran out.
    fn decide_timeout(&mut self, config: &DynamicConfig, out: &mut EngineOutputs) {
        if let Some(decision) = self.undecided.as_ref().map(Undecided::timeout) {
            self.decide(decision, config, out);
        }
    }

    /// Resolves the undecided hold-tap and replays what it held back.
    fn decide(&mut self, decision: Decision, config: &DynamicConfig, out: &mut EngineOutputs) {
        self.resolve(decision, out);
        self.pump(config, out);
    }

    /// Resolves the undecided hold-tap and presses its hold or tap side. The
    /// caller is responsible for running [`KeymapEngine::pump`] afterwards.
    fn resolve(&mut self, decision: Decision, out: &mut EngineOutputs) {
        let Some(hold_tap) = self.undecided.take() else {
            return;
        };
        self.observed = 0;
        let (position, time_ms) = (hold_tap.position, hold_tap.press_time_ms);
        match (decision, hold_tap.hold) {
            (Decision::Tap, _) => {
                self.press_tap(position, hold_tap.tap_code, hold_tap.tap_mods, time_ms, out);
            }
            (Decision::Hold, HoldBinding::Key { code, mods }) => {
                self.press_key(position, code, mods, time_ms, out);
            }
            (Decision::Hold, HoldBinding::Layer(layer)) => self.press_layer(position, layer),
        }
    }

    /// Applies one event to the action stage.
    fn dispatch(&mut self, event: KeyEvent, config: &DynamicConfig, out: &mut EngineOutputs) {
        let KeyEvent {
            position,
            pressed,
            time_ms,
            ..
        } = event;
        if !pressed {
            self.release(position, out);
            return;
        }
        let action = event
            .action
            .unwrap_or_else(|| self.resolve_action(position, config));
        match action {
            Action::NoOp | Action::Transparent => {}
            Action::Key { code, mods } => self.press_key(position, code, mods, time_ms, out),
            Action::MomentaryLayer(layer) => self.press_layer(position, layer),
            Action::ToggleLayer(layer) => self.toggle_layer(layer),
            Action::HoldTap {
                profile_id,
                hold_code,
                hold_mods,
                tap_code,
                tap_mods,
            } => {
                let hold = HoldBinding::Key {
                    code: hold_code,
                    mods: hold_mods,
                };
                let profile = config.hold_tap_profiles.get(usize::from(profile_id));
                self.press_hold_tap(event, profile, hold, tap_code, tap_mods, out);
            }
            Action::LayerTap {
                profile_id,
                layer,
                tap_code,
                tap_mods,
            } => {
                let hold = HoldBinding::Layer(layer);
                let profile = config.hold_tap_profiles.get(usize::from(profile_id));
                self.press_hold_tap(event, profile, hold, tap_code, tap_mods, out);
            }
            Action::BtSelect(profile) => out.push_system_event(SystemEvent::BtSelect(profile)),
            Action::BtDisconnect(profile) => {
                out.push_system_event(SystemEvent::BtDisconnect(profile));
            }
            Action::BtClear => out.push_system_event(SystemEvent::BtClear),
            Action::OutputToggle => out.push_system_event(SystemEvent::OutputToggle),
            Action::Bootloader => out.push_system_event(SystemEvent::Bootloader(None)),
            Action::BootloaderOn(component) => {
                out.push_system_event(SystemEvent::Bootloader(Some(component)));
            }
            Action::SleepNow => out.push_system_event(SystemEvent::SleepNow),
        }
    }

    /// The action a press of `position` performs right now.
    fn resolve_action(&self, position: u8, config: &DynamicConfig) -> Action {
        if usize::from(position) >= MAX_KEYS {
            // Combo presses carry their own action.
            return Action::NoOp;
        }
        (0..MAX_LAYERS)
            .rev()
            .filter(|layer| self.layer_mask >> layer & 1 == 1)
            .map(|layer| config.layers[layer][usize::from(position)])
            .find(|action| *action != Action::Transparent)
            .unwrap_or(Action::NoOp)
    }

    /// Starts a hold-tap: resolves it as a tap at once if `quick_tap_ms` or
    /// `require_prior_idle_ms` applies, otherwise leaves it undecided.
    fn press_hold_tap(
        &mut self,
        event: KeyEvent,
        profile: Option<&HoldTapProfile>,
        hold: HoldBinding,
        tap_code: KeyCode,
        tap_mods: Modifiers,
        out: &mut EngineOutputs,
    ) {
        let KeyEvent {
            position, time_ms, ..
        } = event;
        // A hold-tap that references a profile that does not exist can only
        // tap.
        let Some(profile) = profile else {
            self.press_tap(position, tap_code, tap_mods, time_ms, out);
            return;
        };

        let pressed_within = |window_ms: u16| {
            window_ms > 0
                && self
                    .last_tap_ms
                    .is_some_and(|last| last.saturating_add(u64::from(window_ms)) > time_ms)
        };
        let prior_idle_violated = pressed_within(profile.require_prior_idle_ms);
        let quick_tap =
            self.last_tap_position == Some(position) && pressed_within(profile.quick_tap_ms);

        if prior_idle_violated || quick_tap {
            self.press_tap(position, tap_code, tap_mods, time_ms, out);
        } else {
            self.undecided = Some(Undecided {
                position,
                press_time_ms: time_ms,
                profile: *profile,
                hold,
                tap_code,
                tap_mods,
                first_other: None,
            });
            self.observed = 0;
        }
    }

    /// Presses the tap side of the hold-tap at `position` and remembers it
    /// for `quick_tap_ms`.
    fn press_tap(
        &mut self,
        position: u8,
        code: KeyCode,
        mods: Modifiers,
        time_ms: u64,
        out: &mut EngineOutputs,
    ) {
        self.last_tap_ms = Some(time_ms);
        self.press_key(position, code, mods, time_ms, out);
        self.last_tap_position = Some(position);
    }

    fn press_key(
        &mut self,
        position: u8,
        code: KeyCode,
        mods: Modifiers,
        time_ms: u64,
        out: &mut EngineOutputs,
    ) {
        if !code.is_none() && !code.is_modifier() && self.last_tap_ms.is_none_or(|t| time_ms > t) {
            self.last_tap_ms = Some(time_ms);
            self.last_tap_position = None;
        }
        if let Some(up) = self.retrigger_report(code, mods) {
            // The host already has this usage down under another chord; let
            // it go up first so the new press is seen as a new key-down.
            self.report = up;
            out.push_report(up);
        }
        self.press_order = self.press_order.wrapping_add(1);
        self.held.set(
            usize::from(position),
            Held::Key {
                code,
                mods,
                order: self.press_order,
            },
        );
        self.emit_report(out);
    }

    /// If pressing `code` with chord `mods` must first release the same
    /// usage, because the host has it down for the latest held key with that
    /// code and that key has a different chord, the current report without
    /// that usage.
    #[inline(never)]
    fn retrigger_report(&self, code: KeyCode, mods: Modifiers) -> Option<HidReport> {
        let latest_chord = self
            .held
            .keys()
            .filter_map(|(_, held)| match held {
                Held::Key {
                    code: held_code,
                    mods,
                    order,
                } if held_code == code => Some((order, mods)),
                _ => None,
            })
            .max_by_key(|(order, _)| *order)?
            .1;
        if latest_chord == mods {
            return None;
        }
        let mut up = self.report;
        if let Some(usage) = code.consumer_usage() {
            if up.consumer_usage != usage {
                return None;
            }
            up.consumer_usage = 0;
        } else {
            let usage = code.hid_usage().filter(|_| !code.is_modifier())?;
            if up.overflow_contains(usage) {
                up.overflow[usize::from(usage / 8)] &= !(1 << (usage % 8));
            } else {
                let at = up.keys.iter().position(|key| *key == usage)?;
                up.keys.copy_within(at + 1.., at);
                up.keys[BOOT_REPORT_KEYS - 1] = 0;
            }
        }
        Some(up)
    }

    fn press_layer(&mut self, position: u8, layer: u8) {
        if usize::from(layer) >= MAX_LAYERS {
            return;
        }
        self.held.set(usize::from(position), Held::Layer(layer));
        self.update_layers();
    }

    fn toggle_layer(&mut self, layer: u8) {
        // Layer 0 is the base layer and cannot be switched off.
        if layer != 0 && usize::from(layer) < MAX_LAYERS {
            self.toggled_layers ^= 1 << layer;
            self.update_layers();
        }
    }

    /// Undoes whatever the press of `position` did.
    fn release(&mut self, position: u8, out: &mut EngineOutputs) {
        match self.held.take(usize::from(position)) {
            None | Some(Held::Nothing) => {}
            Some(Held::Key { .. }) => self.emit_report(out),
            Some(Held::Layer(_)) => self.update_layers(),
        }
    }

    /// Active layers as the keys are physically held: like `layer_mask`, but
    /// without layers whose release is still queued behind an undecided
    /// hold-tap. Presses still queued are not known to be layers yet.
    fn physical_layer_mask(&self) -> u8 {
        if self.held.layer_positions() == 0 {
            return self.base_mask();
        }
        let released = self
            .captured
            .iter()
            .filter(|event| !event.pressed)
            .fold(0u128, |set, event| {
                set | 1u128.checked_shl(event.position.into()).unwrap_or(0)
            });
        self.held
            .layers()
            .filter(|(position, _)| released >> position & 1 == 0)
            .fold(self.base_mask(), |mask, (_, layer)| mask | 1 << layer)
    }

    /// Layers active whatever keys are held.
    const fn base_mask(&self) -> u8 {
        1 | self.toggled_layers
    }

    #[inline(never)]
    fn update_layers(&mut self) {
        self.layer_mask = self
            .held
            .layers()
            .fold(self.base_mask(), |mask, (_, layer)| mask | 1 << layer);
    }

    /// Queues the current report if it differs from the last one sent.
    fn emit_report(&mut self, out: &mut EngineOutputs) {
        let report = self.build_report();
        if report != self.report {
            self.report = report;
            out.push_report(report);
        }
    }

    /// Makes the current report the last one sent and returns it, if it
    /// differs from the last one sent.
    fn refresh_report(&mut self) -> Option<HidReport> {
        let report = self.build_report();
        (report != self.report).then(|| {
            self.report = report;
            report
        })
    }

    /// Derives the report from the keys currently held. Keys the host
    /// already has down keep their place; see the module docs.
    fn build_report(&self) -> HidReport {
        let previous = &self.report;
        let mut modifiers = Modifiers::NONE;
        // Bit `u` set: some held key has Keyboard page usage `u`.
        let mut wanted = [0u8; 32];
        // Chord of the most recently pressed keyboard or consumer key.
        let mut chord: Option<(u32, Modifiers)> = None;
        let mut consumer: Option<(u32, u16)> = None;
        let newer = |order: u32, than: Option<u32>| than.is_none_or(|than| order > than);

        for (_, held) in self.held.keys() {
            let Held::Key { code, mods, order } = held else {
                continue;
            };
            if let Some(mask) = code.modifier_mask() {
                modifiers |= mask | mods;
            } else if let Some(usage) = code.consumer_usage() {
                if newer(order, chord.map(|(order, _)| order)) {
                    chord = Some((order, mods));
                }
                if newer(order, consumer.map(|(order, _)| order)) {
                    consumer = Some((order, usage));
                }
            } else if let Some(usage) = code.hid_usage() {
                if newer(order, chord.map(|(order, _)| order)) {
                    chord = Some((order, mods));
                }
                wanted[usize::from(usage / 8)] |= 1 << (usage % 8);
            } else {
                // `KeyCode::NONE` with modifiers is a pure modifier chord.
                modifiers |= mods;
            }
        }
        if let Some((_, mods)) = chord {
            modifiers |= mods;
        }

        let mut report = HidReport {
            modifiers: modifiers.bits(),
            consumer_usage: consumer.map_or(0, |(_, usage)| usage),
            ..HidReport::EMPTY
        };
        let is_wanted = |usage: u8| wanted[usize::from(usage / 8)] >> (usage % 8) & 1 == 1;
        // Keys stay where the host first saw them: moving one between the
        // keyboard and overflow reports could look like a release and press.
        let mut len = 0;
        for usage in previous.keys {
            if usage != 0 && is_wanted(usage) {
                report.keys[len] = usage;
                len += 1;
            }
        }
        for (now, (before, wanted)) in report
            .overflow
            .iter_mut()
            .zip(previous.overflow.iter().zip(wanted))
        {
            *now = before & wanted;
        }
        // New keys, oldest first, take a free slot, else go to overflow. A
        // usage the overflow bitmap cannot carry waits for a free slot.
        // There is rarely more than one, so look for them one at a time.
        let mut placed: Option<u32> = None;
        while let Some((order, usage)) = self
            .held
            .keys()
            .filter_map(|(_, held)| match held {
                Held::Key { code, order, .. } if !code.is_modifier() => {
                    Some((order, code.hid_usage()?))
                }
                _ => None,
            })
            .filter(|(order, usage)| newer(*order, placed) && !report.contains(*usage))
            .min()
        {
            placed = Some(order);
            if len < BOOT_REPORT_KEYS {
                report.keys[len] = usage;
                len += 1;
            } else if usage < HidReport::OVERFLOW_USAGES {
                report.overflow[usize::from(usage / 8)] |= 1 << (usage % 8);
            }
        }
        report
    }
}
