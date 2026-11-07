use super::*;
use core::ffi::c_void;
use std::sync::Mutex;
static SERIAL: Mutex<()> = Mutex::new(());
const QUANTUM: u32 = 1024 * 1024;
const SMALL_POOL: u32 = QUANTUM / 16;
unsafe extern "C" {
    fn vn_heap_init() -> i32;
    fn vn_heap_shutdown();
    fn vn_heap_malloc(size: u32) -> *mut c_void;
    fn vn_heap_memalign(alignment: u32, size: u32) -> *mut c_void;
    fn vn_heap_calloc(count: u32, size: u32) -> *mut c_void;
    fn vn_heap_realloc(pointer: *mut c_void, size: u32) -> *mut c_void;
    fn vn_heap_free(pointer: *mut c_void);
    fn vn_heap_trim() -> i32;
    fn vn_mock_fail(allocation: i32, address: i32, release: i32, mspace: i32);
    fn vn_mock_committed() -> u32;
    fn vn_mock_allocations() -> u32;
    fn vn_mock_releases() -> u32;
}
struct Process;
impl Process {
    fn new() -> Self {
        // SAFETY: SERIAL excludes every other process-heap test. Host SDK calls
        // never replace the host allocator and return actual owned buffers.
        unsafe {
            vn_mock_fail(0, 0, 0, 0);
            assert_eq!(vn_heap_init(), 0);
        }
        configure_main_budget().unwrap();
        Self
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: each test has joined its workers and relinquished its heap
        // pointers. Clear deliberate failure gates before final CRT teardown.
        unsafe {
            vn_mock_fail(0, 0, 0, 0);
            vn_heap_trim();
            vn_heap_shutdown();
        }
        assert_eq!(unsafe { vn_mock_committed() }, 0);
    }
}
#[test]
fn subquantum_payload_arenas_release_while_metadata_stays_live() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let initial = stats().unwrap();
    // Fix these at the real failing sizes, independently of pool/backing policy.
    let anchor = unsafe { vn_heap_malloc(64) };
    assert!(!anchor.is_null());
    let metadata_backing = stats().unwrap();
    for bytes in [524_364, QUANTUM / 4 + 76, QUANTUM / 8 + 76, 2048 + 76] {
        let count = QUANTUM / bytes + 1;
        let mut payloads = Vec::new();
        let mut metadata = Vec::new();
        // SAFETY: each pair owns distinct native allocations. Keep all small
        // objects alive while releasing enough payloads to span an arena.
        unsafe {
            for _ in 0..count {
                let payload = vn_heap_malloc(bytes);
                let header = vn_heap_malloc(64);
                assert!(!payload.is_null() && !header.is_null());
                core::ptr::write_bytes(header, 0x61, 64);
                payloads.push(payload);
                metadata.push(header);
            }
            for payload in payloads {
                vn_heap_free(payload);
            }
            let retained = stats().unwrap();
            assert_eq!(retained.live_allocations, count + 1);
            assert_eq!(
                retained.cpu_committed, metadata_backing.cpu_committed,
                "payload bytes={bytes}"
            );
            for header in metadata {
                assert_eq!(*header.cast::<u8>().add(63), 0x61);
                vn_heap_free(header);
            }
        }
    }
    unsafe { vn_heap_free(anchor) };
    assert_eq!(stats().unwrap().live_allocations, 0);
    assert_eq!(stats().unwrap().cpu_committed, initial.cpu_committed);
}
#[test]
fn pooled_payloads_reuse_their_class_without_retaining_other_classes() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let initial = stats().unwrap();
    // SAFETY: same-sized payloads share backing, while the retained metadata
    // owns a separate size class and remains valid after that backing is freed.
    unsafe {
        let metadata = vn_heap_malloc(64);
        assert!(!metadata.is_null());
        core::ptr::write_bytes(metadata, 0x61, 64);
        let metadata_backing = stats().unwrap();
        for bytes in [8 * 1024, 32 * 1024, 128 * 1024, 256 * 1024] {
            let first = vn_heap_malloc(bytes);
            assert!(!first.is_null());
            let first_backing = stats().unwrap();
            assert_eq!(first_backing.arena_count, metadata_backing.arena_count + 1);
            let second = vn_heap_malloc(bytes);
            assert!(!second.is_null());
            assert_eq!(stats().unwrap().cpu_committed, first_backing.cpu_committed);
            vn_heap_free(first);
            assert_eq!(stats().unwrap().cpu_committed, first_backing.cpu_committed);
            vn_heap_free(second);
            assert_eq!(
                stats().unwrap().cpu_committed,
                metadata_backing.cpu_committed
            );
            assert_eq!(*metadata.cast::<u8>().add(63), 0x61);
        }
        vn_heap_free(metadata);
    }
    assert_eq!(stats().unwrap().cpu_committed, initial.cpu_committed);
}
#[test]
fn small_object_classes_amortize_kernel_calls_and_release_their_backing() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let initial = stats().unwrap();
    // SAFETY: eight live objects per class fit one pool. Kernel call counters
    // are observed under SERIAL, after all concurrent heap workers have ended.
    unsafe {
        let allocations = vn_mock_allocations();
        let releases = vn_mock_releases();
        let mut objects = Vec::new();
        for bytes in [1, 17, 33, 65, 129, 257, 513, 1025, 2049] {
            for _ in 0..8 {
                let object = vn_heap_malloc(bytes);
                assert!(!object.is_null());
                core::ptr::write_bytes(object, 0x61, bytes as usize);
                objects.push((object, bytes));
            }
        }
        let held = stats().unwrap();
        assert_eq!(held.live_allocations, 72);
        assert_eq!(held.arena_count, initial.arena_count + 8);
        assert_eq!(held.cpu_committed, initial.cpu_committed + 8 * SMALL_POOL);
        assert_eq!(vn_mock_allocations() - allocations, 8);
        assert_eq!(vn_mock_releases() - releases, 0);
        for (object, bytes) in objects {
            assert_eq!(*object.cast::<u8>().add(bytes as usize - 1), 0x61);
            vn_heap_free(object);
        }
        assert_eq!(vn_mock_releases() - releases, 8);
        assert_eq!(stats().unwrap().cpu_committed, initial.cpu_committed);
        println!(
            "small classes: objects=72 committed={} extra={} alloc_calls={} free_calls={}",
            held.cpu_committed,
            held.cpu_committed - initial.cpu_committed,
            vn_mock_allocations() - allocations,
            vn_mock_releases() - releases
        );
    }
}
#[test]
fn realloc_between_pooled_classes_preserves_peers_and_releases_old_backing() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let initial = stats().unwrap();
    // SAFETY: peers keep their source arena alive across a class-changing
    // realloc. Every successful replacement transfers the old object's owner.
    unsafe {
        let original = vn_heap_malloc(128 * 1024);
        let peer = vn_heap_malloc(128 * 1024);
        assert!(!original.is_null() && !peer.is_null());
        core::ptr::write_bytes(original, 0x37, 64);
        core::ptr::write_bytes(peer, 0x61, 64);
        let replacement = vn_heap_realloc(original, 64 * 1024);
        assert!(!replacement.is_null());
        assert_eq!(*replacement.cast::<u8>().add(63), 0x37);
        assert_eq!(*peer.cast::<u8>().add(63), 0x61);
        assert_eq!(stats().unwrap().arena_count, initial.arena_count + 2);
        vn_heap_free(peer);
        assert_eq!(stats().unwrap().arena_count, initial.arena_count + 1);
        let metadata = vn_heap_realloc(replacement, 64);
        assert!(!metadata.is_null());
        assert_eq!(*metadata.cast::<u8>().add(63), 0x37);
        assert_eq!(
            stats().unwrap().cpu_committed,
            initial.cpu_committed + SMALL_POOL
        );
        vn_heap_free(metadata);
    }
    assert_eq!(stats().unwrap().cpu_committed, initial.cpu_committed);
}
#[test]
fn half_quantum_dedicated_backing_is_page_rounded_and_retried_after_release_failure() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let initial = stats().unwrap();
    let bytes = 524_364;
    // SAFETY: the failed free leaves its original physical UID charged. Trim
    // retries that owner without consuming the independent metadata object.
    unsafe {
        let metadata = vn_heap_malloc(64);
        assert!(!metadata.is_null());
        let metadata_backing = stats().unwrap();
        let payload = vn_heap_malloc(bytes);
        assert!(!payload.is_null());
        core::ptr::write_bytes(metadata, 0x61, 64);
        let backing = (bytes + 8 + 4096).next_multiple_of(4096);
        let before = stats().unwrap();
        assert_eq!(
            before.cpu_committed,
            metadata_backing.cpu_committed + backing
        );
        assert!(backing < QUANTUM);
        vn_mock_fail(0, 0, 1, 0);
        vn_heap_free(payload);
        assert_eq!(stats().unwrap().live_allocations, 1);
        assert_eq!(stats().unwrap().cpu_committed, before.cpu_committed);
        vn_mock_fail(0, 0, 0, 0);
        assert_eq!(vn_heap_trim(), 1);
        assert_eq!(
            stats().unwrap().cpu_committed,
            metadata_backing.cpu_committed
        );
        assert_eq!(*metadata.cast::<u8>().add(63), 0x61);
        vn_heap_free(metadata);
    }
    assert_eq!(stats().unwrap().cpu_committed, initial.cpu_committed);
}
#[test]
fn large_transient_buffers_release_while_small_metadata_stays_live() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let initial = stats().unwrap();
    let anchor = unsafe { vn_heap_malloc(64) };
    assert!(!anchor.is_null());
    let metadata_backing = stats().unwrap();
    // These payloads require more backing than the ordinary 1 MiB arena,
    // including the exact-quantum request and the captured wire extent.
    for bytes in [1 << 20, (1 << 20) + 76, 2 << 20] {
        // SAFETY: each pointer is owned until its matching free. Metadata must
        // outlive the transient payload without retaining its kernel block.
        unsafe {
            let payload = vn_heap_malloc(bytes);
            assert!(!payload.is_null());
            let metadata = vn_heap_malloc(64);
            assert!(!metadata.is_null());
            core::ptr::write_bytes(metadata, 0x61, 64);
            vn_heap_free(payload);
            let after_payload = stats().unwrap();
            assert_eq!(after_payload.live_allocations, 2);
            assert_eq!(after_payload.cpu_committed, metadata_backing.cpu_committed);
            assert_eq!(*metadata.cast::<u8>().add(63), 0x61);
            vn_heap_free(metadata);
        }
    }
    unsafe { vn_heap_free(anchor) };
    assert_eq!(stats().unwrap().live_allocations, 0);
    assert_eq!(stats().unwrap().cpu_committed, initial.cpu_committed);
}
#[test]
fn growth_alignment_realloc_and_gpu_share_actual_kernel_commitment() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let initial = stats().unwrap();
    assert_eq!(initial.cpu_committed, 1 << 20);
    assert_eq!(initial.main_committed, initial.cpu_committed);
    // SAFETY: non-null returned allocations remain valid until their matching
    // free. Reads/writes are within the requested extents, including realloc.
    unsafe {
        let zero = vn_heap_malloc(0);
        assert!(!zero.is_null());
        let first = vn_heap_memalign(32768, 900_000);
        assert!(!first.is_null());
        assert_eq!(first as usize % 32768, 0);
        core::ptr::write_bytes(first, 0x37, 900_000);
        let next = vn_heap_realloc(first, 2 << 20);
        assert!(!next.is_null());
        assert_eq!(*next.cast::<u8>().add(899_999), 0x37);
        let during = stats().unwrap();
        assert_eq!(during.main_committed, vn_mock_committed());
        assert!(during.cpu_committed > initial.cpu_committed);
        let gpu = during.main_limit - during.main_committed;
        let gpu_ticket = crate::memory::MainCommit::reserve(gpu as usize).unwrap();
        assert!(!try_reserve_main(1));
        let failed = vn_heap_realloc(next, 10 << 20);
        assert!(failed.is_null());
        assert_eq!(*next.cast::<u8>().add(899_999), 0x37);
        drop(gpu_ticket);
        let minimum = vn_heap_realloc(next, 0);
        assert!(!minimum.is_null());
        assert_eq!(*minimum.cast::<u8>(), 0x37);
        vn_heap_free(minimum);
        vn_heap_free(zero);
    }
    let end = stats().unwrap();
    assert_eq!(end.cpu_committed, initial.cpu_committed);
    assert_eq!(end.main_committed, end.cpu_committed);
    assert_eq!(end.live_allocations, 0);
}
#[test]
fn ordinary_allocations_share_arenas_and_realloc_moves_between_lifetime_classes() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let initial = stats().unwrap();
    // SAFETY: every successful realloc transfers its old pointer; failed
    // replacements and the independent metadata owner remain live.
    unsafe {
        let small = vn_heap_malloc(64);
        assert!(!small.is_null());
        let ordinary_backing = stats().unwrap();
        let metadata = vn_heap_malloc(96);
        assert!(!metadata.is_null());
        core::ptr::write_bytes(small, 0x37, 64);
        core::ptr::write_bytes(metadata, 0x61, 96);
        assert_eq!(
            stats().unwrap().cpu_committed,
            ordinary_backing.cpu_committed
        );
        assert_eq!(stats().unwrap().arena_count, ordinary_backing.arena_count);
        let large = vn_heap_realloc(small, (1 << 20) + 76);
        assert!(!large.is_null());
        assert_eq!(*large.cast::<u8>().add(63), 0x37);
        let dedicated = stats().unwrap();
        let shorter = vn_heap_realloc(large, 1 << 20);
        assert!(!shorter.is_null());
        assert_eq!(*shorter.cast::<u8>().add(63), 0x37);
        assert_eq!(stats().unwrap().cpu_committed, dedicated.cpu_committed);
        let ordinary = vn_heap_realloc(shorter, 64);
        assert!(!ordinary.is_null());
        assert_eq!(*ordinary.cast::<u8>().add(63), 0x37);
        assert_eq!(*metadata.cast::<u8>().add(95), 0x61);
        assert_eq!(
            stats().unwrap().cpu_committed,
            ordinary_backing.cpu_committed
        );
        vn_heap_free(ordinary);
        vn_heap_free(metadata);
    }
    assert_eq!(stats().unwrap().live_allocations, 0);
    assert_eq!(stats().unwrap().cpu_committed, initial.cpu_committed);
}
#[test]
fn realloc_class_change_failure_preserves_source_and_physical_commitment() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let initial = stats().unwrap();
    // SAFETY: simulated GPU tickets only reserve admission, and neither failed
    // realloc consumes its source. All retained data lies within its extent.
    unsafe {
        let small = vn_heap_malloc(64);
        assert!(!small.is_null());
        core::ptr::write_bytes(small, 0x37, 64);
        let before = stats().unwrap();
        let ticket = crate::memory::MainCommit::reserve(
            (before.main_limit - before.main_committed) as usize,
        )
        .unwrap();
        let occupied = stats().unwrap();
        assert!(vn_heap_realloc(small, 2 << 20).is_null());
        assert_eq!(*small.cast::<u8>().add(63), 0x37);
        assert_eq!(stats().unwrap().cpu_committed, occupied.cpu_committed);
        assert_eq!(stats().unwrap().main_committed, occupied.main_committed);
        assert_eq!(stats().unwrap().live_allocations, occupied.live_allocations);
        drop(ticket);
        let large = vn_heap_realloc(small, 2 << 20);
        assert!(!large.is_null());
        let before = stats().unwrap();
        let ticket = crate::memory::MainCommit::reserve(
            (before.main_limit - before.main_committed) as usize,
        )
        .unwrap();
        let occupied = stats().unwrap();
        // This pooled class has no arena yet. Moving out of a dedicated arena
        // must fail atomically while MAIN is fully admitted.
        assert!(vn_heap_realloc(large, 128 * 1024).is_null());
        assert_eq!(*large.cast::<u8>().add(63), 0x37);
        assert_eq!(stats().unwrap().cpu_committed, occupied.cpu_committed);
        assert_eq!(stats().unwrap().main_committed, occupied.main_committed);
        assert_eq!(stats().unwrap().live_allocations, occupied.live_allocations);
        drop(ticket);
        let replacement = vn_heap_realloc(large, 128 * 1024);
        assert!(!replacement.is_null());
        assert_eq!(*replacement.cast::<u8>().add(63), 0x37);
        vn_heap_free(replacement);
    }
    let end = stats().unwrap();
    assert_eq!(end.live_allocations, 0);
    assert_eq!(end.cpu_committed, initial.cpu_committed);
    assert_eq!(end.main_committed, initial.main_committed);
}
#[test]
fn dedicated_release_failure_retains_only_its_own_uid_and_commitment() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let initial = stats().unwrap();
    // SAFETY: a failed physical release retains the dead arena's original UID;
    // the ordinary metadata remains independently owned through retry.
    unsafe {
        let metadata = vn_heap_malloc(64);
        assert!(!metadata.is_null());
        let metadata_backing = stats().unwrap();
        let payload = vn_heap_malloc((1 << 20) + 76);
        assert!(!payload.is_null());
        core::ptr::write_bytes(metadata, 0x61, 64);
        let before = stats().unwrap();
        vn_mock_fail(0, 0, 1, 0);
        vn_heap_free(payload);
        let retired = stats().unwrap();
        assert_eq!(retired.live_allocations, 1);
        assert_eq!(retired.cpu_committed, before.cpu_committed);
        assert_eq!(retired.main_committed, vn_mock_committed());
        assert_eq!(retired.release_failures, before.release_failures + 1);
        assert_eq!(retired.last_error, -44);
        assert_eq!(vn_heap_trim(), 0);
        assert_eq!(stats().unwrap().cpu_committed, before.cpu_committed);
        vn_mock_fail(0, 0, 0, 0);
        assert_eq!(vn_heap_trim(), 1);
        assert_eq!(
            stats().unwrap().cpu_committed,
            metadata_backing.cpu_committed
        );
        assert_eq!(*metadata.cast::<u8>().add(63), 0x61);
        vn_heap_free(metadata);
    }
    assert_eq!(stats().unwrap().live_allocations, 0);
    assert_eq!(stats().unwrap().cpu_committed, initial.cpu_committed);
}
#[test]
fn alignment_backing_larger_than_the_quantum_is_also_exclusive() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let initial = stats().unwrap();
    // SAFETY: the allocation satisfies the requested power-of-two alignment,
    // and its whole arena must return despite the independent small owner.
    unsafe {
        let ordinary = vn_heap_malloc(64);
        assert!(!ordinary.is_null());
        let ordinary_backing = stats().unwrap();
        let aligned = vn_heap_memalign(1 << 20, 64);
        assert!(!aligned.is_null());
        assert_eq!(aligned as usize % (1 << 20), 0);
        vn_heap_free(aligned);
        assert_eq!(
            stats().unwrap().cpu_committed,
            ordinary_backing.cpu_committed
        );
        vn_heap_free(ordinary);
    }
    assert_eq!(stats().unwrap().cpu_committed, initial.cpu_committed);
}
#[test]
fn rollback_retains_failed_release_uid_and_refunds_only_after_physical_free() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    // SAFETY: the SDK error gates affect only this serialized test; no failed
    // allocation is exposed. A failed free retains its complete backing block.
    unsafe {
        assert!(vn_heap_memalign(3, 4).is_null());
        assert!(vn_heap_calloc(u32::MAX, 2).is_null());
        let before = stats().unwrap().cpu_committed;
        vn_mock_fail(0, 1, 1, 0);
        assert!(vn_heap_malloc(2 << 20).is_null());
        let retired = stats().unwrap();
        assert!(retired.cpu_committed > before);
        assert_eq!(retired.main_committed, vn_mock_committed());
        assert_eq!(retired.last_error, -44);
        vn_mock_fail(0, 0, 0, 0);
        assert_eq!(vn_heap_trim(), 1);
        assert_eq!(stats().unwrap().cpu_committed, before);
        let published = vn_heap_malloc(2 << 20);
        assert!(!published.is_null());
        vn_mock_fail(0, 0, 1, 0);
        vn_heap_free(published);
        let held = stats().unwrap();
        assert_eq!(held.live_allocations, 0);
        assert!(held.cpu_committed > before);
        assert_eq!(held.main_committed, vn_mock_committed());
        vn_mock_fail(0, 0, 0, 0);
        assert_eq!(vn_heap_trim(), 1);
        assert_eq!(stats().unwrap().cpu_committed, before);
        vn_mock_fail(0, 0, 0, 1);
        assert!(vn_heap_malloc(2 << 20).is_null());
        assert_eq!(stats().unwrap().cpu_committed, before);
        vn_mock_fail(1, 0, 0, 0);
        assert!(vn_heap_malloc(2 << 20).is_null());
        assert_eq!(stats().unwrap().cpu_committed, before);
        vn_mock_fail(0, 0, 0, 0);
        let p = vn_heap_calloc(1, 64);
        assert!(!p.is_null());
        assert_eq!(*p.cast::<u8>().add(63), 0);
        vn_heap_free(p);
    }
}
#[test]
fn concurrent_allocations_and_cross_thread_free_preserve_single_owner() {
    let _serial = SERIAL.lock().unwrap();
    let _process = Process::new();
    let threads: Vec<_> = (0..4)
        .map(|_| {
            std::thread::spawn(|| {
                for _ in 0..128 {
                    // SAFETY: each worker owns its allocation. Kernel mock mutexes
                    // serialize the same production descriptor/mspace critical section.
                    unsafe {
                        let p = vn_heap_malloc(4096);
                        assert!(!p.is_null());
                        core::ptr::write_bytes(p, 0x55, 4096);
                        let address = p as usize;
                        std::thread::spawn(move || vn_heap_free(address as *mut c_void))
                            .join()
                            .unwrap();
                    }
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(stats().unwrap().live_allocations, 0);
    assert_eq!(
        stats().unwrap().main_committed,
        stats().unwrap().cpu_committed
    );
}
