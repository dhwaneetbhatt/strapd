use super::*;
#[cfg(target_pointer_width = "64")]
use crate::sanitize::{Selection, tokenize};

#[test]
fn exhausted_ordinals_return_an_error() {
    let last = BTreeSet::from([u32::MAX]);
    assert_eq!(next_ordinal(u32::MAX - 2, &last), Ok(u32::MAX - 1));
    assert_eq!(
        next_ordinal(u32::MAX - 1, &last).unwrap_err(),
        "Vault capacity exceeded"
    );
    assert_eq!(
        next_ordinal(u32::MAX, &BTreeSet::new()).unwrap_err(),
        "Vault capacity exceeded"
    );
}

#[test]
fn unrepresentable_slot_allocation_returns_an_error() {
    let mut kind = Kind::default();
    assert_eq!(
        kind.reserve_slots(usize::MAX).unwrap_err(),
        "Vault capacity exceeded"
    );
    assert!(kind.values.is_empty());
}

#[test]
#[cfg(target_pointer_width = "64")]
fn exceeding_value_capacity_rolls_back_slots_and_reservations() {
    let mut vault = Vault::default();
    tokenize("password=first\n[PASSWORD_2]", Selection::ALL, &mut vault).unwrap();
    // Simulate a nearly full value region without allocating it.
    vault.lengths.values = u32::MAX - 4;
    let before = vault.clone();
    let error = tokenize(
        "[PASSWORD_3] [EMAIL_8]\npassword=next\npassword=too-long",
        Selection::ALL,
        &mut vault,
    )
    .unwrap_err();
    assert_eq!(error, "Vault capacity exceeded");
    assert_eq!(vault, before);
    assert_eq!(
        tokenize("password=next", Selection::ALL, &mut vault).unwrap(),
        "password=[PASSWORD_3]",
    );
}

#[test]
#[cfg(target_pointer_width = "64")]
fn exhausting_slot_or_reservation_count_does_not_change_state() {
    let mut vault = Vault::default();
    vault.lengths.slots = u32::MAX;
    let before = vault.clone();
    assert_eq!(
        tokenize("password=first", Selection::ALL, &mut vault).unwrap_err(),
        "Vault capacity exceeded"
    );
    assert_eq!(vault, before);

    vault.lengths.reserved = u32::MAX - 1;
    let before = vault.clone();
    assert_eq!(
        tokenize("[EMAIL_1] [PASSWORD_1]", Selection::ALL, &mut vault).unwrap_err(),
        "Vault capacity exceeded"
    );
    assert_eq!(vault, before);
}
