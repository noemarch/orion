//! The lock that keeps one runtime per session.
//!
//! The lock is the operating system's, held on a file the daemon keeps open for
//! its whole life. A second daemon cannot take it, and a crashed daemon's lock
//! is released by the kernel, so a recycled pid in the file cannot keep a
//! session locked forever. The pid written into the file is a name for the
//! owner, not the exclusion itself.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::error::{OrionError, Result};
use crate::runtime::transport::{ensure_runtime_dir, runtime_dir, sanitize};

/// The lock that keeps one runtime per session.
///
/// Dropping it releases the lock. The file stays behind: it names the last
/// owner, and unlinking it would let a runtime that opened the old file race a
/// newcomer that opened a fresh one.
pub struct RuntimeLock {
    file: File,
}

/// Where the Windows byte-range lock sits: past the pid text, so diagnostics
/// can still read the owner.
#[cfg(windows)]
const PID_LOCK_OFFSET: u32 = 4096;

impl RuntimeLock {
    /// Takes the lock for `session`, or reports that another runtime has it.
    pub fn acquire(session: &str) -> Result<Self> {
        let dir = ensure_runtime_dir()?;
        let path = dir.join(format!("{}.lock", sanitize(session)));
        // A file left by a crashed or older runtime carries a stale pid but no
        // lock, so opening an existing file is safe: the OS, not the pid,
        // decides whether the session is taken.
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        if !try_lock(&file)? {
            return Err(OrionError::Internal(format!(
                "a runtime already holds the lock for session `{session}`"
            )));
        }
        // The pid is written after the lock, so a reader never sees a pid whose
        // owner is not the lock's owner.
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        writeln!(file, "{}", std::process::id())?;
        file.flush()?;
        Ok(Self { file })
    }

    /// Whether a runtime already holds the lock for `session`.
    pub fn is_held(session: &str) -> bool {
        is_held_at(&runtime_dir(), session)
    }

    /// Whether a runtime already holds the lock for `session` in `dir`.
    pub fn is_held_at(dir: &Path, session: &str) -> bool {
        let Ok(file) = OpenOptions::new()
            .read(true)
            .write(true)
            .open(lock_path_at(dir, session))
        else {
            // No file means no runtime has ever taken the session.
            return false;
        };
        match try_lock(&file) {
            // Holding the probe lock means nobody else did; the drop releases it.
            Ok(true) => false,
            Ok(false) => true,
            // A probe that cannot decide is reported as held: refusing to start
            // a second runtime is the safe side of the guess.
            Err(_) => true,
        }
    }
}

impl Drop for RuntimeLock {
    fn drop(&mut self) {
        release(&self.file);
    }
}

fn lock_path_at(dir: &Path, session: &str) -> PathBuf {
    dir.join(format!("{}.lock", sanitize(session)))
}

/// Whether a runtime already holds the lock for `session` in `dir` — the
/// directory-taking form of [`RuntimeLock::is_held`], for callers (the
/// `service status` verb) that resolve a state directory themselves.
pub fn is_held_at(dir: &Path, session: &str) -> bool {
    RuntimeLock::is_held_at(dir, session)
}

/// The pid named in the lock file, for diagnostics only.
pub fn lock_owner(session: &str) -> Option<u32> {
    lock_owner_at(&runtime_dir(), session)
}

/// The pid named in the lock file in `dir`, for diagnostics only.
pub fn lock_owner_at(dir: &Path, session: &str) -> Option<u32> {
    fs::read_to_string(lock_path_at(dir, session))
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[cfg(windows)]
fn try_lock(file: &File) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, HANDLE};
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    // SAFETY: `OVERLAPPED` is a plain-old-data struct; all-zero is its ready state.
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    // The lock sits far past the pid text. Windows range locks are mandatory,
    // so locking byte 0 would also make the file unreadable for diagnostics.
    overlapped.Anonymous.Anonymous.Offset = PID_LOCK_OFFSET;
    // SAFETY: `file` owns a valid handle for the duration of the call, and
    // `overlapped` outlives it.
    let locked = unsafe {
        LockFileEx(
            file.as_raw_handle() as HANDLE,
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut overlapped,
        )
    };
    if locked != 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
        return Ok(false);
    }
    Err(error)
}

#[cfg(windows)]
fn release(file: &File) {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
    use windows_sys::Win32::System::IO::OVERLAPPED;

    // SAFETY: `OVERLAPPED` is a plain-old-data struct; all-zero is its ready state.
    let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
    overlapped.Anonymous.Anonymous.Offset = PID_LOCK_OFFSET;
    // SAFETY: the handle is still owned by `file`, and the range matches the one
    // `try_lock` took. A failure here means the lock is already gone, which is
    // the same state this call wants.
    unsafe {
        UnlockFileEx(file.as_raw_handle() as HANDLE, 0, 1, 0, &mut overlapped);
    }
}

#[cfg(unix)]
fn try_lock(file: &File) -> io::Result<bool> {
    use std::os::unix::io::AsRawFd;

    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;

    // SAFETY: `flock` takes an open descriptor and plain flags; it neither
    // reads nor writes memory.
    let locked = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
    if locked == 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.kind() == io::ErrorKind::WouldBlock {
        return Ok(false);
    }
    Err(error)
}

#[cfg(unix)]
fn release(file: &File) {
    use std::os::unix::io::AsRawFd;

    extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    const LOCK_UN: i32 = 8;

    // SAFETY: `flock` takes an open descriptor and plain flags; it neither
    // reads nor writes memory.
    unsafe {
        flock(file.as_raw_fd(), LOCK_UN);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    fn unique_session(tag: &str) -> String {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        format!(
            "{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    #[test]
    fn the_second_runtime_cannot_take_the_lock() {
        let session = unique_session("second");
        let lock = RuntimeLock::acquire(&session).expect("the first runtime takes the lock");
        assert!(
            RuntimeLock::is_held(&session),
            "the lock is reported as held"
        );

        let second = RuntimeLock::acquire(&session);
        assert!(second.is_err(), "a second runtime must be refused");
        drop(lock);
    }

    #[test]
    fn the_lock_is_free_again_when_it_is_dropped() {
        let session = unique_session("free");
        let lock = RuntimeLock::acquire(&session).expect("the first runtime takes the lock");
        drop(lock);

        assert!(!RuntimeLock::is_held(&session), "the lock is released");
        let again = RuntimeLock::acquire(&session).expect("the lock is free again");
        drop(again);
    }

    #[test]
    fn a_lock_left_by_a_dead_process_is_taken_over() {
        let session = unique_session("stale");
        ensure_runtime_dir().expect("the runtime directory exists");
        let path = lock_path_at(&runtime_dir(), &session);
        // A pid no machine hands out: negative as a unix pid, invalid as a win32 pid.
        std::fs::write(&path, "4294967294\n").expect("a dead owner's lock file");
        assert!(!RuntimeLock::is_held(&session), "a dead pid holds nothing");

        let lock = RuntimeLock::acquire(&session).expect("the stale lock is taken over");
        assert!(
            RuntimeLock::is_held(&session),
            "the new owner holds the lock"
        );
        drop(lock);
    }

    /// A pid file naming a live process that never took the lock — a recycled
    /// pid, which is what kept session `default` locked on Windows — must not
    /// block the session.
    #[test]
    fn a_lock_naming_a_live_process_is_taken_over() {
        let session = unique_session("recycled");
        ensure_runtime_dir().expect("the runtime directory exists");
        let path = lock_path_at(&runtime_dir(), &session);
        std::fs::write(&path, format!("{}\n", std::process::id()))
            .expect("a lock file naming a live pid");

        let lock = RuntimeLock::acquire(&session).expect("an unlocked file blocks nobody");
        assert_eq!(
            lock_owner(&session),
            Some(std::process::id()),
            "the new owner writes its own pid"
        );
        drop(lock);
        assert!(
            !RuntimeLock::is_held(&session),
            "dropping releases the lock"
        );
    }
}
