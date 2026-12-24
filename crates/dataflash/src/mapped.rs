//! Memory-mapped log files that survive their file going away.
//!
//! A read from a mapped file whose bytes are gone (its drive removed, a network share
//! dropped, the file cut short or overwritten in place) is a hardware fault, not a failed
//! read: the process is killed. Here such a fault is caught instead, if it lands in a file
//! mapped by [`map`]: the whole mapping is replaced, at the same address, with zero-filled
//! memory, the read goes on (and reads zero), and the file is listed by [`unreadable`] so
//! the app can say so. A fault anywhere else is passed on to whatever handled it before.
//!
//! Signal handlers can't take locks or allocate, so the mappings are kept in a fixed table
//! of atomics ([`SLOTS`]); their paths, needed only outside the handler, separately.

use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::Mutex;

/// Files mapped at once at most; past this a file is read instead.
const SLOT_COUNT: usize = 64;

/// A slot's state.
const FREE: u8 = 0;
/// Mapped and readable.
const MAPPED: u8 = 1;
/// A fault was caught; the mapping is being replaced.
const REPLACING: u8 = 2;
/// Replaced with zeros.
const ZEROED: u8 = 3;
/// Couldn't be replaced: the fault is passed on.
const FAILED: u8 = 4;
/// Being claimed or released (not yet or no longer looked at by the handler).
const CLAIMING: u8 = 5;

struct Slot {
    start: AtomicUsize,
    len: AtomicUsize,
    state: AtomicU8,
}

#[allow(clippy::declare_interior_mutable_const)]
const EMPTY: Slot = Slot { start: AtomicUsize::new(0), len: AtomicUsize::new(0), state: AtomicU8::new(FREE) };
static SLOTS: [Slot; SLOT_COUNT] = [EMPTY; SLOT_COUNT];
/// Faults caught so far.
static CAUGHT: AtomicU64 = AtomicU64::new(0);
/// Each claimed slot's file, with a number for that mapping of it (never reused).
static PATHS: Mutex<Vec<(usize, u64, PathBuf)>> = Mutex::new(Vec::new());
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Faults caught so far in mapped files: a cheap check before [`unreadable`].
pub fn faults_caught() -> u64 {
    CAUGHT.load(Ordering::Acquire)
}

/// Mapped files still open whose bytes went away while open (their values not read
/// before then read as zeros), each with a number for that opening of it: the same file
/// opened again and lost again has a new one.
pub fn unreadable() -> Vec<(u64, PathBuf)> {
    let paths = PATHS.lock().unwrap_or_else(|e| e.into_inner());
    paths
        .iter()
        .filter(|(i, _, _)| SLOTS[*i].state.load(Ordering::Acquire) == ZEROED)
        .map(|(_, id, p)| (*id, p.clone()))
        .collect()
}

/// A memory-mapped file, guarded as the module describes.
pub(crate) struct Mapped {
    map: ManuallyDrop<memmap2::Mmap>,
    slot: usize,
}

impl AsRef<[u8]> for Mapped {
    fn as_ref(&self) -> &[u8] {
        &self.map
    }
}

/// Map `file` (at `path`), or `None` if it can't be mapped or guarded: the caller reads it
/// instead.
pub(crate) fn map(file: &std::fs::File, path: &Path) -> Option<Mapped> {
    if !install() {
        return None;
    }
    let slot = SLOTS
        .iter()
        .position(|s| s.state.compare_exchange(FREE, CLAIMING, Ordering::AcqRel, Ordering::Relaxed).is_ok())?;
    // SAFETY: read-only; a change to the file while mapped either shows in its values (read
    // as untrusted bytes: every read is bounds-checked) or faults, and the fault is caught.
    let map = match unsafe { memmap2::Mmap::map(file) } {
        Ok(m) if !m.is_empty() => m,
        _ => {
            SLOTS[slot].state.store(FREE, Ordering::Release);
            return None;
        }
    };
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    PATHS.lock().unwrap_or_else(|e| e.into_inner()).push((slot, id, path.to_path_buf()));
    let s = &SLOTS[slot];
    s.start.store(map.as_ptr() as usize, Ordering::Release);
    s.len.store(map.len(), Ordering::Release);
    s.state.store(MAPPED, Ordering::Release);
    Some(Mapped { map: ManuallyDrop::new(map), slot })
}

impl Mapped {
    /// Whether its bytes went away (a fault was caught): what was read since is zeros.
    pub(crate) fn lost(&self) -> bool {
        SLOTS[self.slot].state.load(Ordering::Acquire) == ZEROED
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        let s = &SLOTS[self.slot];
        // Nothing reads the mapping now (this is its last owner), so no fault is under way.
        let zeroed = s.state.swap(CLAIMING, Ordering::AcqRel) == ZEROED;
        let (start, len) = (s.start.swap(0, Ordering::AcqRel), s.len.swap(0, Ordering::AcqRel));
        PATHS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(i, _, _)| *i != self.slot);
        // SAFETY: dropped once, here. Over zeros, unmapping the view fails harmlessly on
        // Windows (released below) and releases the zeros elsewhere.
        unsafe { ManuallyDrop::drop(&mut self.map) };
        if zeroed {
            release_zeros(start, len);
        }
        s.state.store(FREE, Ordering::Release);
    }
}

thread_local! {
    /// Where this thread last retried a read over zeros it didn't put there itself.
    /// (Initialized constant, so reading it in a signal handler allocates nothing.)
    static RETRIED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Called on a fault at `addr` (`start` true for a failed read; false for an access to
/// a mapping being replaced, as can happen on Windows). True if the faulting read can be
/// retried: the fault was in a guarded mapping, now zeros.
fn recover(addr: usize, start: bool) -> bool {
    for s in &SLOTS {
        let base = s.start.load(Ordering::Acquire);
        let len = s.len.load(Ordering::Acquire);
        if base == 0 || addr < base || addr - base >= len {
            continue;
        }
        let first = start && s.state.compare_exchange(MAPPED, REPLACING, Ordering::AcqRel, Ordering::Acquire).is_ok();
        if first {
            RETRIED.with(|r| r.set(0));
            let ok = zero_fill(base, len);
            s.state.store(if ok { ZEROED } else { FAILED }, Ordering::Release);
            if ok {
                CAUGHT.fetch_add(1, Ordering::AcqRel);
            }
            return ok;
        }
        // Another thread is replacing it, or has: retry the read once. A second fault at
        // the same place over zeros is no read (a write, say, to the read-only zeros) and
        // would repeat forever, so it is passed on.
        loop {
            match s.state.load(Ordering::Acquire) {
                REPLACING => std::hint::spin_loop(),
                ZEROED => return RETRIED.with(|r| r.replace(addr)) != addr,
                _ => return false,
            }
        }
    }
    false
}

#[cfg(unix)]
mod sys {
    use std::sync::OnceLock;

    #[cfg(target_os = "macos")]
    const SIGNALS: [libc::c_int; 2] = [libc::SIGBUS, libc::SIGSEGV];
    #[cfg(not(target_os = "macos"))]
    const SIGNALS: [libc::c_int; 1] = [libc::SIGBUS];

    /// The handlers before ours, per signal in `SIGNALS`.
    static PREVIOUS: [OnceLock<libc::sigaction>; SIGNALS.len()] = [const { OnceLock::new() }; SIGNALS.len()];

    pub(super) fn install() -> bool {
        static DONE: OnceLock<bool> = OnceLock::new();
        *DONE.get_or_init(|| {
            for (n, (&sig, prev)) in SIGNALS.iter().zip(&PREVIOUS).enumerate() {
                // SAFETY: plain sigaction calls with initialized structs.
                let ok = unsafe {
                    let mut old: libc::sigaction = std::mem::zeroed();
                    let mut new: libc::sigaction = std::mem::zeroed();
                    new.sa_sigaction = handler as *const () as libc::sighandler_t;
                    new.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
                    libc::sigemptyset(&mut new.sa_mask);
                    libc::sigaction(sig, std::ptr::null(), &mut old) == 0
                        && prev.set(old).is_ok()
                        && libc::sigaction(sig, &new, std::ptr::null_mut()) == 0
                };
                if !ok {
                    // Put back those already replaced: none is guarded, so none is ours.
                    for (&sig, prev) in SIGNALS.iter().zip(&PREVIOUS).take(n) {
                        if let Some(old) = prev.get() {
                            // SAFETY: restores the handler sigaction reported.
                            unsafe { libc::sigaction(sig, old, std::ptr::null_mut()) };
                        }
                    }
                    return false;
                }
            }
            true
        })
    }

    /// The calling thread's `errno`, which the handler leaves as it found it: the code it
    /// interrupted may be about to read it.
    fn errno() -> *mut libc::c_int {
        // SAFETY: each returns the calling thread's errno, valid for the thread's life.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            unsafe { libc::__errno_location() }
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        {
            unsafe { libc::__error() }
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "android",
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd"
        )))]
        {
            std::ptr::null_mut()
        }
    }

    extern "C" fn handler(sig: libc::c_int, info: *mut libc::siginfo_t, ctx: *mut libc::c_void) {
        // SAFETY: the kernel passes a valid siginfo for a fault.
        #[cfg(target_os = "macos")]
        let addr = unsafe { (*info).si_addr } as usize;
        #[cfg(not(target_os = "macos"))]
        let addr = unsafe { (*info).si_addr() } as usize;
        let errno = errno();
        // SAFETY: the thread's own errno, or null where it isn't known.
        let saved = (!errno.is_null()).then(|| unsafe { *errno });
        let caught = super::recover(addr, true);
        if let Some(e) = saved {
            // SAFETY: as above.
            unsafe { *errno = e };
        }
        if caught {
            return;
        }
        // Not ours: as the handler before would have.
        let prev = SIGNALS.iter().position(|&s| s == sig).and_then(|i| PREVIOUS[i].get());
        // SAFETY: calls the previous handler as it was installed, or restores the default
        // so the fault, repeated on return, ends the process as it would have.
        unsafe {
            match prev {
                Some(p) if p.sa_sigaction != libc::SIG_DFL && p.sa_sigaction != libc::SIG_IGN => {
                    if p.sa_flags & libc::SA_SIGINFO != 0 {
                        let f: extern "C" fn(libc::c_int, *mut libc::siginfo_t, *mut libc::c_void) =
                            std::mem::transmute(p.sa_sigaction);
                        f(sig, info, ctx);
                    } else {
                        let f: extern "C" fn(libc::c_int) = std::mem::transmute(p.sa_sigaction);
                        f(sig);
                    }
                }
                _ => {
                    let mut dfl: libc::sigaction = std::mem::zeroed();
                    dfl.sa_sigaction = libc::SIG_DFL;
                    libc::sigaction(sig, &dfl, std::ptr::null_mut());
                }
            }
        }
    }

    /// Replace the pages at `start` with zero-filled ones, in one step.
    pub(super) fn zero_fill(start: usize, len: usize) -> bool {
        // SAFETY: `start..start + len` is a mapping of ours; MAP_FIXED replaces it whole.
        unsafe {
            libc::mmap(
                start as *mut libc::c_void,
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED,
                -1,
                0,
            ) != libc::MAP_FAILED
        }
    }

    /// The zeros are unmapped with the mapping they replaced.
    pub(super) fn release_zeros(_: usize, _: usize) {}
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, EXCEPTION_IN_PAGE_ERROR};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    use windows_sys::Win32::System::Memory::{
        UnmapViewOfFile, VirtualAlloc, VirtualFree, MEMORY_MAPPED_VIEW_ADDRESS, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE,
        PAGE_READONLY,
    };

    pub(super) fn install() -> bool {
        static DONE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        // SAFETY: registers a handler that lives as long as the process.
        *DONE.get_or_init(|| unsafe { !AddVectoredExceptionHandler(1, Some(handler)).is_null() })
    }

    unsafe extern "system" fn handler(p: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: Windows passes a valid exception record.
        let rec = unsafe { &*(*p).ExceptionRecord };
        // For both, the first parameter is the kind of access (0 a read, 1 a write, 8 an
        // execute) and the second its address. Mapped logs are only read: a write to the
        // read-only zeros put in a view's place would fault again forever if continued.
        if rec.NumberParameters >= 2 && rec.ExceptionInformation[0] == 0 {
            let addr = rec.ExceptionInformation[1];
            let caught = match rec.ExceptionCode {
                EXCEPTION_IN_PAGE_ERROR => super::recover(addr, true),
                // A read of a view another thread has just unmapped to replace.
                EXCEPTION_ACCESS_VIOLATION => super::recover(addr, false),
                _ => false,
            };
            if caught {
                return EXCEPTION_CONTINUE_EXECUTION;
            }
        }
        EXCEPTION_CONTINUE_SEARCH
    }

    /// Replace the view at `start` with zero-filled memory. Not in one step: if something
    /// else takes the address between the two, it fails and the fault is passed on.
    pub(super) fn zero_fill(start: usize, len: usize) -> bool {
        // SAFETY: `start` is a view of ours, replaced by memory of ours at the same place.
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: start as *mut _ }) != 0
                && VirtualAlloc(start as *const _, len, MEM_RESERVE | MEM_COMMIT, PAGE_READONLY) as usize == start
        }
    }

    pub(super) fn release_zeros(start: usize, _: usize) {
        // SAFETY: allocated by `zero_fill`, and nothing reads it now.
        unsafe { VirtualFree(start as *mut _, 0, MEM_RELEASE) };
    }
}

#[cfg(not(any(unix, windows)))]
mod sys {
    pub(super) fn install() -> bool {
        false
    }
    pub(super) fn zero_fill(_: usize, _: usize) -> bool {
        false
    }
    pub(super) fn release_zeros(_: usize, _: usize) {}
}

use sys::{install, release_zeros, zero_fill};

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A mapped file cut short while open: reading past its new end reads zeros, instead
    /// of ending the process, and the file is listed as unreadable.
    #[cfg(unix)]
    #[test]
    fn a_file_cut_short_reads_as_zeros() {
        let dir = std::env::temp_dir().join(format!("strake-mapped-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cut.bin");
        std::fs::File::create(&path).unwrap().write_all(&vec![0xAA; 256 << 10]).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let m = map(&file, &path).expect("mapped");
        let bytes: &[u8] = m.as_ref();
        assert_eq!(bytes[200 << 10], 0xAA);
        assert!(!unreadable().iter().any(|(_, p)| p == &path));
        let before = faults_caught();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(0).unwrap();
        // Past the end now: a fault, caught.
        assert_eq!(std::hint::black_box(bytes)[200 << 10], 0);
        assert_eq!(bytes[0], 0, "the whole mapping is zeros");
        assert!(faults_caught() > before);
        assert!(unreadable().iter().any(|(_, p)| p == &path));
        drop(m);
        assert!(!unreadable().iter().any(|(_, p)| p == &path), "listed only while open");
        // The slot is free again: mapping and dropping again works.
        std::fs::write(&path, vec![1u8; 64 << 10]).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let m = map(&file, &path).expect("mapped again");
        assert_eq!(m.as_ref()[100], 1);
        drop(m);
        let _ = std::fs::remove_dir_all(dir);
    }
}
