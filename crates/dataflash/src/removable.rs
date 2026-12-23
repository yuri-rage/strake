//! Whether a file is on a drive that can go away while it is open: an SD card, a USB drive,
//! a network share. A memory-mapped file there crashes the process when the drive goes,
//! so such files are read instead. When it cannot tell, it says they can.

use std::path::Path;

/// Linux: the file's mount, from `/proc/self/mountinfo`. A network or user-space (FUSE)
/// file system can go away; so can a block device on USB, an SD card, or one marked
/// removable, or a LUKS or LVM volume on one.
#[cfg(target_os = "linux")]
pub(crate) fn may_vanish(path: &Path) -> bool {
    let (Ok(path), Ok(info)) = (std::fs::canonicalize(path), std::fs::read_to_string("/proc/self/mountinfo")) else {
        return true;
    };
    let Some((fstype, source)) = mount_of(&path, &info) else { return true };
    const REMOTE: &[&str] = &["nfs", "nfs4", "cifs", "smb3", "smbfs", "ncpfs", "9p", "afs", "ceph", "davfs", "sshfs"];
    if REMOTE.contains(&fstype.as_str()) || (fstype.starts_with("fuse") && fstype != "fuseblk") {
        return true;
    }
    if !source.starts_with("/dev/") {
        // In memory, or on another mount's drive. Any other file system without a device
        // (virtiofs, vboxsf, a cluster file system) may be a share that can go away.
        const LOCAL: &[&str] = &["tmpfs", "ramfs", "overlay", "zfs"];
        return !LOCAL.contains(&fstype.as_str());
    }
    // The block device in sysfs (a partition's directory is inside its disk's).
    let dev = std::fs::canonicalize(&source).unwrap_or_else(|_| source.clone().into());
    let Some(name) = dev.file_name() else { return true };
    let Ok(sys) = std::fs::canonicalize(Path::new("/sys/class/block").join(name)) else { return true };
    block_may_vanish(&sys, 0)
}

/// Whether the block device at `sys` (its canonical sysfs directory) is on USB, an SD card
/// or a removable disk, or is built on one: a LUKS or LVM volume (`dm-N`) is a virtual
/// device whose `slaves` are the partitions under it.
#[cfg(target_os = "linux")]
fn block_may_vanish(sys: &Path, depth: usize) -> bool {
    if sys.to_string_lossy().contains("/usb") {
        return true;
    }
    let read = |p: &Path| std::fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default();
    if [sys, sys.parent().unwrap_or(sys)]
        .iter()
        .any(|d| read(&d.join("removable")) == "1" || read(&d.join("device/type")) == "SD")
    {
        return true;
    }
    // Stacks are shallow (LVM on LUKS on a partition); the limit only guards a cycle.
    depth < 8
        && std::fs::read_dir(sys.join("slaves")).is_ok_and(|dir| {
            dir.flatten().any(|e| std::fs::canonicalize(e.path()).is_ok_and(|s| block_may_vanish(&s, depth + 1)))
        })
}

/// The file system type and source of the mount holding `path` (canonical), from the text
/// of `/proc/self/mountinfo`: the last of the longest mount points that contain it.
#[cfg(any(target_os = "linux", test))]
fn mount_of(path: &Path, mountinfo: &str) -> Option<(String, String)> {
    let mut best: Option<(usize, String, String)> = None;
    for line in mountinfo.lines() {
        let Some((pre, post)) = line.split_once(" - ") else { continue };
        let Some(point) = pre.split(' ').nth(4).map(unescape) else { continue };
        let mut rest = post.split(' ');
        let (Some(fstype), Some(source)) = (rest.next(), rest.next()) else { continue };
        let depth = Path::new(&point).components().count();
        if path.starts_with(&point) && best.as_ref().is_none_or(|b| depth >= b.0) {
            best = Some((depth, fstype.to_string(), unescape(source)));
        }
    }
    best.map(|(_, t, s)| (t, s))
}

/// A mountinfo field with its octal escapes (`\040` for a space) undone.
#[cfg(any(target_os = "linux", test))]
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let oct = b.get(i + 1..i + 4).filter(|d| b[i] == b'\\' && d.iter().all(|c| (b'0'..=b'7').contains(c)));
        match oct {
            Some(d) => {
                out.push(d.iter().fold(0u8, |a, c| a.wrapping_mul(8).wrapping_add(c - b'0')));
                i += 4;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// macOS: external drives, disk images and network shares are mounted under `/Volumes`
/// (the startup disk's own volumes are not reached through it).
#[cfg(target_os = "macos")]
pub(crate) fn may_vanish(path: &Path) -> bool {
    std::fs::canonicalize(path).map_or(true, |p| p.starts_with("/Volumes"))
}

/// Windows: anything but a fixed drive (a network path, a removable or optical drive).
#[cfg(windows)]
pub(crate) fn may_vanish(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let Ok(p) = std::fs::canonicalize(path) else { return true };
    let Some(Component::Prefix(prefix)) = p.components().next() else { return true };
    let letter = match prefix.kind() {
        Prefix::Disk(l) | Prefix::VerbatimDisk(l) => l,
        _ => return true,
    };
    let root: Vec<u16> = format!("{}:\\", letter as char).encode_utf16().chain([0]).collect();
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: `root` is a NUL-terminated UTF-16 string that outlives the call.
    unsafe { GetDriveTypeW(root.as_ptr()) != DRIVE_FIXED }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(crate) fn may_vanish(_: &Path) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_holding_a_path() {
        let info = "\
22 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw
40 22 0:35 / /home rw shared:2 - btrfs /dev/nvme0n1p3 rw
61 40 8:17 / /home/u/SD\\040Card rw,nosuid shared:30 - vfat /dev/sdb1 rw
62 40 0:50 / /home/u/share rw shared:31 - cifs //nas/logs rw
63 22 0:51 / /home2 rw - ext4 /dev/sdc1 rw";
        let at = |p: &str| mount_of(Path::new(p), info).map(|(t, s)| format!("{t} {s}"));
        assert_eq!(at("/home/u/SD Card/00000001.BIN").as_deref(), Some("vfat /dev/sdb1"));
        assert_eq!(at("/home/u/logs/a.bin").as_deref(), Some("btrfs /dev/nvme0n1p3"));
        assert_eq!(at("/home/u/share/a.bin").as_deref(), Some("cifs //nas/logs"));
        // A mount point is a whole path component, not a prefix of one.
        assert_eq!(at("/home2/a.bin").as_deref(), Some("ext4 /dev/sdc1"));
        assert_eq!(at("/tmp/a.bin").as_deref(), Some("ext4 /dev/nvme0n1p2"));
        assert_eq!(unescape("a\\040b\\134c\\9"), "a b\\c\\9");
    }

    /// A file in this crate's folder is on the machine's own drive here (not a network or
    /// removable one), which is where the tests run.
    #[test]
    #[cfg(target_os = "linux")]
    fn local_files_stay_mapped() {
        if std::env::var_os("CI").is_none() {
            assert!(!may_vanish(Path::new(env!("CARGO_MANIFEST_DIR"))));
        }
    }
}
