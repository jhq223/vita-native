use super::*;
use crate::graphics::{
    completion::{Completion, Flight, collect},
    fault::Fault,
    pressure::{Domain, Pressure},
    retained::Retained,
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
    sync::Arc,
};

const CDRAM_FULL: i32 = 0x80024309_u32 as i32;

fn exhausted(bytes: u64) -> Error {
    Error::Allocation {
        domain: "physical CDRAM",
        requested: bytes,
        available: Some(0),
        committed: 16,
        code: CDRAM_FULL,
    }
}
fn completion<T>(notification: &Cell<u32>, value: u32, leases: Vec<T>) -> Rc<Completion<T>> {
    Rc::new(Completion {
        address: notification.as_ptr(),
        value,
        done: Cell::new(false),
        leases: RefCell::new(leases),
        staging: 0,
        #[cfg(feature = "profiling")]
        profile: Default::default(),
    })
}
struct Storage {
    freed: Rc<Cell<u64>>,
    bytes: u64,
}
impl Drop for Storage {
    fn drop(&mut self) {
        self.freed.set(self.freed.get() + self.bytes);
    }
}

#[test]
fn successful_construction_does_not_submit_or_poll() {
    let fault = Fault::default();
    assert_eq!(
        resource(|| Ok(37), || fault.check(), || panic!("no pressure")).unwrap(),
        37
    );
}

#[test]
fn allocation_pressure_submits_recording_once_and_reclaims_only_after_notification() {
    let pressure = Pressure::default();
    let fault = Fault::default();
    let pool = Rc::new(RefCell::new(Retained::new(8)));
    pressure.register(Domain::Cdram, &pool);
    let freed = Rc::new(Cell::new(0));
    let owner = Rc::new(Storage {
        freed: freed.clone(),
        bytes: 8,
    });
    let weak = Rc::downgrade(&owner);
    pool.borrow_mut().touch(&owner, 8);
    let mut recording = Some(owner);
    let notification = Cell::new(0);
    let mut flights = VecDeque::new();
    let mut free = Vec::new();
    let constructs = Cell::new(0);
    let allocations = Cell::new(0);
    let submitted = Cell::new(0);
    let uid = resource(
        || {
            constructs.set(constructs.get() + 1);
            pressure.allocate(Domain::Cdram, 8, &fault, || {
                allocations.set(allocations.get() + 1);
                if freed.get() >= 8 { 41 } else { CDRAM_FULL }
            })
        },
        || fault.check(),
        || {
            assert_eq!(constructs.get(), 1);
            let owner = recording.take().unwrap();
            submitted.set(submitted.get() + 1);
            flights.push_back(Flight {
                slot: 0,
                token: completion(&notification, 17, vec![owner]),
            });
            collect(&mut flights, &mut free, || fault.check())?;
            assert_eq!(weak.strong_count(), 2);
            assert_eq!(freed.get(), 0);
            assert_eq!(flights.len(), 1);
            // The wait must observe this original notification generation.
            notification.set(17);
            collect(&mut flights, &mut free, || fault.check())?;
            assert_eq!(free, [0]);
            assert_eq!(weak.strong_count(), 1); // only the idle arena retention
            Ok(true)
        },
    )
    .unwrap();
    assert_eq!(uid, 41);
    assert_eq!(constructs.get(), 2);
    assert_eq!(submitted.get(), 1);
    assert_eq!(allocations.get(), 3); // failed request, then idle reclamation retry
    assert_eq!(freed.get(), 8);
    assert!(weak.upgrade().is_none());
}

#[test]
fn a_larger_request_retires_multiple_flights_without_replaying_their_work() {
    let pressure = Pressure::default();
    let fault = Fault::default();
    let pool = Rc::new(RefCell::new(Retained::new(16)));
    pressure.register(Domain::Cdram, &pool);
    let freed = Rc::new(Cell::new(0));
    let notifications = [Cell::new(0), Cell::new(0)];
    let mut flights = VecDeque::new();
    for (slot, notification) in notifications.iter().enumerate() {
        let owner = Rc::new(Storage {
            freed: freed.clone(),
            bytes: 8,
        });
        pool.borrow_mut().touch(&owner, 8);
        flights.push_back(Flight {
            slot,
            token: completion(notification, slot as u32 + 1, vec![owner]),
        });
    }
    let mut free = Vec::new();
    let constructs = Cell::new(0);
    let waits = Cell::new(0);
    let uid = resource(
        || {
            constructs.set(constructs.get() + 1);
            pressure.allocate(Domain::Cdram, 16, &fault, || {
                if freed.get() >= 16 { 53 } else { CDRAM_FULL }
            })
        },
        || fault.check(),
        || {
            let flight = flights.front().unwrap();
            let slot = flight.slot;
            waits.set(waits.get() + 1);
            assert_eq!(slot, waits.get() - 1);
            notifications[slot].set(flight.token.value);
            let pending = flights.len();
            collect(&mut flights, &mut free, || fault.check())?;
            Ok(flights.len() < pending)
        },
    )
    .unwrap();
    assert_eq!(uid, 53);
    assert_eq!(constructs.get(), 3);
    assert_eq!(waits.get(), 2);
    assert_eq!(free, [0, 1]);
    assert_eq!(freed.get(), 16);
}

#[test]
fn a_mismatched_notification_cannot_release_storage_or_retry_construction() {
    let fault = Fault::default();
    let freed = Rc::new(Cell::new(0));
    let notification = Cell::new(6);
    let owner = Rc::new(Storage {
        freed: freed.clone(),
        bytes: 8,
    });
    let weak = Rc::downgrade(&owner);
    let mut flights = VecDeque::from([Flight {
        slot: 0,
        token: completion(&notification, 7, vec![owner]),
    }]);
    let mut free = Vec::new();
    let constructs = Cell::new(0);
    let result = resource::<()>(
        || {
            constructs.set(constructs.get() + 1);
            Err(exhausted(8))
        },
        || fault.check(),
        || {
            let pending = flights.len();
            collect(&mut flights, &mut free, || fault.check())?;
            Ok(flights.len() < pending)
        },
    );
    assert!(matches!(
        result,
        Err(Error::Allocation {
            requested: 8,
            code: CDRAM_FULL,
            ..
        })
    ));
    assert_eq!(constructs.get(), 1);
    assert_eq!(freed.get(), 0);
    assert!(weak.upgrade().is_some());
    assert!(free.is_empty());
    notification.set(7);
    collect(&mut flights, &mut free, || fault.check()).unwrap();
    assert_eq!(freed.get(), 8);
}

#[test]
fn pressure_stops_after_the_last_submission_and_preserves_the_native_error() {
    let attempts = Cell::new(0);
    let retirements = Cell::new(0);
    let error = resource::<()>(
        || {
            attempts.set(attempts.get() + 1);
            Err(exhausted(64))
        },
        || Ok(()),
        || {
            retirements.set(retirements.get() + 1);
            Ok(retirements.get() == 1)
        },
    )
    .unwrap_err();
    assert_eq!((attempts.get(), retirements.get()), (2, 2));
    assert!(matches!(
        error,
        Error::Allocation {
            domain: "physical CDRAM",
            requested: 64,
            available: Some(0),
            committed: 16,
            code: CDRAM_FULL
        }
    ));
}

#[test]
fn permanent_and_application_policy_failures_do_not_submit_work() {
    for error in [
        Error::Invalid("layout"),
        Error::Unsupported("format"),
        Error::Sdk("map", -19),
        Error::Budget {
            domain: "native upload staging",
            requested: 17,
            limit: 16,
        },
        Error::Admission(crate::memory::MemoryBudgetError::Capacity(
            "host MAIN quota".into(),
        )),
    ] {
        let mut error = Some(error);
        assert!(
            resource::<()>(
                || Err(error.take().unwrap()),
                || Ok(()),
                || panic!("permanent failure")
            )
            .is_err()
        );
    }
}

#[test]
fn allocation_errors_require_the_same_physical_domain_and_sdk_exhaustion_codes() {
    for (domain, code) in [
        ("physical CDRAM", -19),
        ("physical MAIN", CDRAM_FULL),
        ("other allocator", CDRAM_FULL),
    ] {
        let mut error = Some(Error::Allocation {
            domain,
            code,
            requested: 8,
            available: None,
            committed: 0,
        });
        let result = resource::<()>(
            || Err(error.take().unwrap()),
            || Ok(()),
            || panic!("nonpressure allocation"),
        );
        assert!(matches!(result, Err(Error::Allocation { code: actual, .. }) if actual == code));
    }
    for (domain, code) in [
        ("physical MAIN", 0x80024302_u32 as i32),
        ("physical MAIN", 0x80024303_u32 as i32),
        ("physical CDRAM", CDRAM_FULL),
    ] {
        let first = Cell::new(true);
        assert_eq!(
            resource(
                || if first.replace(false) {
                    Err(Error::Allocation {
                        domain,
                        code,
                        requested: 8,
                        available: None,
                        committed: 0,
                    })
                } else {
                    Ok(5)
                },
                || Ok(()),
                || Ok(true),
            )
            .unwrap(),
            5
        );
    }
}

#[test]
fn physical_accounting_exhaustion_can_retire_existing_gpu_owners() {
    for domain in ["physical MAIN", "physical CDRAM"] {
        let first = Cell::new(true);
        let waits = Cell::new(0);
        assert_eq!(
            resource(
                || if first.replace(false) {
                    Err(Error::Budget {
                        domain,
                        requested: 8,
                        limit: 0,
                    })
                } else {
                    Ok(3)
                },
                || Ok(()),
                || {
                    waits.set(waits.get() + 1);
                    Ok(true)
                },
            )
            .unwrap(),
            3
        );
        assert_eq!(waits.get(), 1);
    }
}

#[test]
fn partial_construction_is_dropped_before_retirement_and_terminal_cleanup_stops_retry() {
    let fault = Fault::default();
    let freed = Rc::new(Cell::new(0));
    let result = resource::<()>(
        || {
            let _partial = Storage {
                freed: freed.clone(),
                bytes: 4,
            };
            Err(exhausted(8))
        },
        || fault.check(),
        || {
            assert_eq!(freed.get(), 4);
            Err(fault.record("notification wait", -23))
        },
    );
    assert!(
        matches!(result, Err(Error::Terminal(error)) if error.operation == "notification wait" && error.code == -23)
    );
    let first = fault.get().unwrap();
    let result = resource::<()>(
        || panic!("sticky fault"),
        || fault.check(),
        || panic!("sticky fault"),
    );
    assert!(matches!(result, Err(Error::Terminal(error)) if Arc::ptr_eq(&first, &error)));
}

#[test]
fn constructor_or_retirement_cleanup_fault_wins_over_the_recoverable_error() {
    for during_retirement in [false, true] {
        let fault = Fault::default();
        let attempts = Cell::new(0);
        let result = resource::<()>(
            || {
                attempts.set(attempts.get() + 1);
                if !during_retirement {
                    fault.record("failed construction cleanup", -29);
                }
                Err(exhausted(8))
            },
            || fault.check(),
            || {
                assert!(during_retirement);
                fault.record("retired owner cleanup", -31);
                Ok(false)
            },
        );
        assert!(
            matches!(result, Err(Error::Terminal(error)) if error.code == if during_retirement { -31 } else { -29 })
        );
        assert_eq!(attempts.get(), 1);
    }
}

#[test]
fn actual_completed_owner_cleanup_fault_keeps_the_notification_slot_and_stops_retry() {
    struct Poison(Fault);
    impl Drop for Poison {
        fn drop(&mut self) {
            self.0.record("unmap completed allocation", -43);
        }
    }
    let fault = Fault::default();
    let notification = Cell::new(0);
    let token = completion(&notification, 11, vec![Poison(fault.clone())]);
    let mut flights = VecDeque::from([Flight {
        slot: 3,
        token: token.clone(),
    }]);
    let mut free = Vec::new();
    let attempts = Cell::new(0);
    let result = resource::<()>(
        || {
            attempts.set(attempts.get() + 1);
            Err(exhausted(8))
        },
        || fault.check(),
        || {
            notification.set(11);
            collect(&mut flights, &mut free, || fault.check())?;
            Ok(true)
        },
    );
    assert!(
        matches!(result, Err(Error::Terminal(error)) if error.code == -43 && error.operation == "unmap completed allocation")
    );
    assert_eq!(attempts.get(), 1);
    assert!(token.done.get());
    assert_eq!(flights.len(), 1);
    assert!(free.is_empty());
}
