//! The memory available to the app: what it could take without the system swapping (free
//! memory plus what the system would give up, such as its file cache).

/// Bytes available, if the system says.
#[cfg(target_os = "linux")]
pub(crate) fn available() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = info.lines().find(|l| l.starts_with("MemAvailable:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// macOS: free, inactive, purgeable and speculative pages (what Activity Monitor would
/// not count as used).
#[cfg(target_os = "macos")]
#[allow(deprecated)] // `mach_host_self`: libc points to the mach2 crate, not needed for one call
pub(crate) fn available() -> Option<u64> {
    // Asked for once: each `mach_host_self` adds a send right to the port.
    static HOST: std::sync::OnceLock<libc::mach_port_t> = std::sync::OnceLock::new();
    // SAFETY: mach_host_self has no preconditions.
    let host = *HOST.get_or_init(|| unsafe { libc::mach_host_self() });
    // SAFETY: host_statistics64 fills at most `count` integers of `stats`.
    unsafe {
        let mut stats: libc::vm_statistics64 = std::mem::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        let r = libc::host_statistics64(host, libc::HOST_VM_INFO64, std::ptr::from_mut(&mut stats).cast(), &mut count);
        if r != libc::KERN_SUCCESS {
            return None;
        }
        let pages = u64::from(stats.free_count)
            + u64::from(stats.inactive_count)
            + u64::from(stats.purgeable_count)
            + u64::from(stats.speculative_count);
        Some(pages * libc::vm_page_size as u64)
    }
}

/// Windows: physical memory available.
#[cfg(windows)]
pub(crate) fn available() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: the struct's length is set, as the call requires.
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        (GlobalMemoryStatusEx(&mut m) != 0).then_some(m.ullAvailPhys)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn available() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test]
    fn some_memory_is_available() {
        let a = super::available().expect("known on this system");
        assert!(a > 16 << 20, "{a} bytes");
    }
}
