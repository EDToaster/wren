//! Tests of the directed advertising choice.

use super::{direct_first_burst, direct_to, link_was_private, listen_window_ms};

#[test]
fn skip_the_directed_prefix_only_on_fast_system_off_wake() {
    assert!(!direct_first_burst(true, true));
    assert!(direct_first_burst(false, true));
    assert!(direct_first_burst(true, false));
    assert!(direct_first_burst(false, false));
}

#[test]
fn fast_listening_is_bounded_and_never_applies_to_pairing() {
    assert_eq!(listen_window_ms(true, true, true), Some(3000));
    assert_eq!(listen_window_ms(true, false, true), Some(600));
    for active in [false, true] {
        assert_eq!(listen_window_ms(false, active, true), None);
        assert_eq!(listen_window_ms(true, active, false), None);
    }
}

const PUBLIC: [u8; 6] = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
const STATIC: [u8; 6] = [0x11, 0x22, 0x33, 0x44, 0x55, 0xC6];
const RESOLVABLE: [u8; 6] = [0x11, 0x22, 0x33, 0x44, 0x55, 0x46];
const NON_RESOLVABLE: [u8; 6] = [0x11, 0x22, 0x33, 0x44, 0x55, 0x06];

#[test]
fn a_link_is_private_when_resolved_or_from_a_resolvable_address() {
    assert!(link_was_private(0x02, PUBLIC));
    assert!(link_was_private(0x03, STATIC));
    assert!(link_was_private(0x01, RESOLVABLE));
    assert!(!link_was_private(0x00, PUBLIC));
    assert!(!link_was_private(0x01, STATIC));
    assert!(!link_was_private(0x01, NON_RESOLVABLE));
}

#[test]
fn a_host_without_an_irk_is_targeted_at_its_identity() {
    assert!(direct_to(0x00, PUBLIC, false, None));
    assert!(direct_to(0x01, STATIC, false, Some(false)));
}

#[test]
fn a_host_with_an_irk_needs_a_private_last_link() {
    // A host that connects from its public address may ignore an
    // advertisement aimed at one of its private addresses.
    assert!(!direct_to(0x00, PUBLIC, true, None));
    assert!(!direct_to(0x00, PUBLIC, true, Some(false)));
    assert!(direct_to(0x00, PUBLIC, true, Some(true)));
    assert!(direct_to(0x01, STATIC, true, Some(true)));
}

#[test]
fn only_an_identity_address_can_be_targeted() {
    assert!(!direct_to(0x01, RESOLVABLE, false, None));
    assert!(!direct_to(0x01, NON_RESOLVABLE, true, Some(true)));
    assert!(!direct_to(0x02, PUBLIC, false, None));
}
