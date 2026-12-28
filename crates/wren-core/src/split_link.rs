//! Retry policy for bringing up the link between the halves.
//!
//! The Bluetooth stack runs one security handshake at a time for all links.
//! A half that links while a computer is still encrypting is refused, so the
//! central has to ask again: nothing else will.

/// Pause before asking for security again after the stack refused.
pub const SECURITY_RETRY_MS: u32 = 50;

/// How long to keep asking. With the time a granted handshake may take, it
/// ends about when the other half drops a link that is still not usable.
pub const SECURITY_RETRY_FOR_MS: u32 = 7_000;

/// Pause after a failed attempt at a link: short at first, since most
/// failures right after a wake are passing, then doubling, so a peer that
/// keeps failing cannot keep the radio busy.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RetryBackoff {
    next_ms: u32,
}

impl RetryBackoff {
    /// The first pause.
    pub const FIRST_MS: u32 = 250;
    /// The longest pause.
    pub const MAX_MS: u32 = 5_000;

    /// Starts at the first pause.
    pub const fn new() -> Self {
        Self {
            next_ms: Self::FIRST_MS,
        }
    }

    /// The pause to take after this failure.
    pub fn failed(&mut self) -> u32 {
        let pause = self.next_ms;
        self.next_ms = pause.saturating_mul(2).min(Self::MAX_MS);
        pause
    }

    /// An attempt worked: the next failure starts over.
    pub fn succeeded(&mut self) {
        *self = Self::new();
    }
}

impl Default for RetryBackoff {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_starts_short_and_doubles_to_its_limit() {
        let mut backoff = RetryBackoff::new();
        let pauses: [u32; 7] = core::array::from_fn(|_| backoff.failed());
        assert_eq!(pauses, [250, 500, 1_000, 2_000, 4_000, 5_000, 5_000]);
    }

    #[test]
    fn a_working_link_resets_the_backoff() {
        let mut backoff = RetryBackoff::new();
        for _ in 0..10 {
            backoff.failed();
        }
        backoff.succeeded();
        assert_eq!(backoff.failed(), RetryBackoff::FIRST_MS);
    }
}
