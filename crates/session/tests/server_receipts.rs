use guild_session::server::receipts::{Admission, OperationId, Pool, ReceiptError, Receipts};
use std::time::{Duration, Instant};
use uuid::Uuid;

const RETRY: Duration = Duration::from_secs(10);

#[test]
fn lost_response_recovers_pending_and_then_the_original_result() {
    let now = Instant::now();
    let caller = Uuid::new_v4();
    let boot = Uuid::new_v4();
    let mut receipts = Receipts::new(boot, 2, 64, RETRY);
    let epoch = receipts.issue(caller, now).unwrap();
    let op = OperationId::new(epoch);

    assert_eq!(
        receipts.admit(caller, op, b"open:a", 12, now),
        Ok(Admission::New)
    );
    assert_eq!(
        receipts.admit(caller, op, b"open:a", 12, now),
        Ok(Admission::Pending)
    );
    receipts.finish(op, b"runtime-a").unwrap();
    assert_eq!(
        receipts.admit(caller, op, b"open:a", 12, now + RETRY),
        Ok(Admission::Replay(b"runtime-a"))
    );
    assert_eq!(
        receipts.admit(caller, op, b"open:b", 12, now + RETRY),
        Err(ReceiptError::ConflictingIntent)
    );
}

#[test]
fn expired_window_never_admits_an_operation_and_new_owner_cannot_reuse_it() {
    let now = Instant::now();
    let caller = Uuid::new_v4();
    let mut receipts = Receipts::new(Uuid::new_v4(), 2, 64, RETRY);
    let epoch = receipts.issue(caller, now).unwrap();
    let op = OperationId::new(epoch);
    assert_eq!(
        receipts.admit(Uuid::new_v4(), op, b"open:a", 1, now),
        Err(ReceiptError::UnknownOutcome)
    );
    let mut replacement = Receipts::new(Uuid::new_v4(), 2, 64, RETRY);
    assert_eq!(
        replacement.admit(caller, op, b"open:a", 1, now),
        Err(ReceiptError::UnknownOutcome)
    );
    assert_eq!(
        receipts.admit(caller, op, b"open:a", 1, now + RETRY),
        Err(ReceiptError::UnknownOutcome)
    );
    assert_eq!(
        receipts.lookup(caller, op, b"open:a", now + RETRY),
        Err(ReceiptError::UnknownOutcome)
    );
    assert_ne!(receipts.issue(caller, now + RETRY).unwrap(), epoch);
}

#[test]
fn receipt_without_space_cannot_be_admitted_and_cannot_evict_an_unexpired_result() {
    let now = Instant::now();
    let caller = Uuid::new_v4();
    let mut receipts = Receipts::new(Uuid::new_v4(), 2, 14, RETRY);
    let epoch = receipts.issue(caller, now).unwrap();
    let first = OperationId::new(epoch);
    let second = OperationId::new(epoch);

    assert_eq!(
        receipts.admit(caller, first, b"open:a", 8, now),
        Ok(Admission::New)
    );
    receipts.finish(first, b"a").unwrap();
    assert_eq!(
        receipts.admit(caller, second, b"open:b", 8, now),
        Err(ReceiptError::Full)
    );
    assert_eq!(
        receipts.admit(caller, first, b"open:a", 8, now),
        Ok(Admission::Replay(b"a"))
    );
    let later = now + RETRY * 2;
    assert_eq!(
        receipts.admit(caller, first, b"open:a", 8, later),
        Err(ReceiptError::UnknownOutcome)
    );
    let fresh = OperationId::new(receipts.issue(caller, later).unwrap());
    assert_eq!(
        receipts.admit(caller, fresh, b"open:b", 8, later),
        Ok(Admission::New)
    );
}

#[test]
fn control_capacity_remains_after_ordinary_admission_fills_and_cannot_be_reused() {
    let now = Instant::now();
    let caller = Uuid::new_v4();
    let mut receipts =
        Receipts::new(Uuid::new_v4(), 3, 24, RETRY).with_reserve(Pool::Control, 2, 16);
    let epoch = receipts.issue(caller, now).unwrap();
    let input = OperationId::new(epoch);
    assert_eq!(
        receipts.admit(caller, input, b"input", 3, now),
        Ok(Admission::New)
    );
    assert_eq!(
        receipts.admit(caller, OperationId::new(epoch), b"input", 3, now),
        Err(ReceiptError::Full)
    );
    assert_eq!(
        receipts.admit_from(Pool::Control, caller, input, b"close", 3, now),
        Err(ReceiptError::ConflictingIntent)
    );
    for control in [b"close", b"stop!"].iter() {
        let op = OperationId::new(epoch);
        assert_eq!(
            receipts.admit_from(Pool::Control, caller, op, *control, 3, now),
            Ok(Admission::New)
        );
        receipts.finish(op, b"ok").unwrap();
        assert_eq!(
            receipts.admit_from(Pool::Control, caller, op, *control, 3, now),
            Ok(Admission::Replay(b"ok"))
        );
    }
    assert_eq!(
        receipts.admit_from(
            Pool::Control,
            caller,
            OperationId::new(epoch),
            b"stop!",
            3,
            now
        ),
        Err(ReceiptError::Full)
    );
}

#[test]
fn settled_input_cannot_spend_resize_open_or_control_admissions() {
    let now = Instant::now();
    let caller = Uuid::new_v4();
    let mut book = Receipts::new(Uuid::new_v4(), 5, 40, RETRY)
        .with_reserve(Pool::Input, 1, 8)
        .with_reserve(Pool::Control, 2, 16);
    let epoch = book.issue(caller, now).unwrap();
    let input = OperationId::new(epoch);
    let admit = |book: &mut Receipts, pool, op, intent: &[u8]| {
        book.admit_from(pool, caller, op, intent, 2, now)
            .map(|status| match status {
                Admission::New => true,
                Admission::Pending | Admission::Replay(_) => false,
            })
    };
    assert_eq!(admit(&mut book, Pool::Input, input, b"input"), Ok(true));
    book.finish(input, b"ok").unwrap();
    assert_eq!(
        admit(&mut book, Pool::Input, OperationId::new(epoch), b"input"),
        Err(ReceiptError::Full)
    );
    assert_eq!(
        admit(&mut book, Pool::Ordinary, input, b"resize"),
        Err(ReceiptError::ConflictingIntent)
    );
    for (pool, intent) in [
        (Pool::Ordinary, b"resize".as_slice()),
        (Pool::Ordinary, b"open"),
        (Pool::Control, b"close"),
        (Pool::Control, b"stop"),
    ] {
        assert_eq!(
            admit(&mut book, pool, OperationId::new(epoch), intent),
            Ok(true)
        );
    }
    assert_eq!(
        book.admit_from(Pool::Input, caller, input, b"input", 2, now),
        Ok(Admission::Replay(b"ok"))
    );
}

#[test]
fn renewing_near_expiry_rotates_admission_without_discarding_old_receipts() {
    let now = Instant::now();
    let caller = Uuid::new_v4();
    let mut receipts = Receipts::new(Uuid::new_v4(), 3, 24, RETRY);
    let first = receipts.issue(caller, now).unwrap();
    let op = OperationId::new(first);
    assert_eq!(
        receipts.admit(caller, op, b"input", 3, now),
        Ok(Admission::New)
    );
    receipts.finish(op, b"ok").unwrap();
    let min = Duration::from_secs(3);
    assert_eq!(
        receipts.issue_with_lifetime(caller, now + Duration::from_secs(2), min),
        Ok((first, Duration::from_secs(8)))
    );
    let (second, remaining) = receipts
        .issue_with_lifetime(caller, now + Duration::from_secs(8), min)
        .unwrap();
    assert_ne!(second, first);
    assert_eq!(remaining, RETRY);
    assert_eq!(
        receipts.admit(caller, op, b"input", 3, now + RETRY),
        Ok(Admission::Replay(b"ok"))
    );
}
