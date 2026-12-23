//! Whether a file is on a drive that can go away while it is open: an SD card, a USB drive,
//! a network share. A memory-mapped file there crashes the process when the drive goes,
//! so such files are read instead. When it cannot tell, it says they can.

use std::path::Path;

/// Linux: the file's mount, from `/proc/self/mountinfo`. A network or user-space (FUSE)
/// file system can go away; so can a block device on USB, an SD card, a disk marked
/// removable or behind an external port (Thunderbolt), a LUKS or LVM volume on one, or a
/// loop device whose file is on one.
#[cfg(target_os = "linux")]
pub(crate) fn may_vanish(path: &Path) -> bool {
    may_vanish_within(path, 0)
}

#[cfg(target_os = "linux")]
fn may_vanish_within(path: &Path, depth: usize) -> bool {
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
    block_may_vanish(&sys, depth, &|f: &Path| may_vanish_within(f, depth + 1))
}

/// Whether the block device at `sys` (its canonical sysfs directory) is on USB, an SD card
/// or a removable disk, or is built on one: a LUKS or LVM volume (`dm-N`) is a virtual
/// device whose `slaves` are the partitions under it, and a loop device's is a file, which
/// `file` judges.
#[cfg(any(target_os = "linux", test))]
fn block_may_vanish(sys: &Path, depth: usize, file: &dyn Fn(&Path) -> bool) -> bool {
    // Stacks are shallow (LVM on LUKS on a partition, a loop file on one); the limit only
    // guards a cycle.
    if depth >= 8 {
        return true;
    }
    if sys.to_string_lossy().contains("/usb") {
        return true;
    }
    let read = |p: &Path| std::fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default();
    if read(&sys.join("device/type")) == "SD" || sys.parent().is_some_and(|p| read(&p.join("device/type")) == "SD") {
        return true;
    }
    // A disk (and, for a partition, the disk it is in) says `removable` 1; a device on the
    // way to it says "removable" when it is behind a port the kernel knows is external, a
    // Thunderbolt or USB4 dock's PCIe link included.
    if sys.ancestors().take_while(|d| *d != Path::new("/sys/devices")).any(|d| {
        let r = read(&d.join("removable"));
        r == "1" || r == "removable"
    }) {
        return true;
    }
    // A partition of a loop device (`losetup -P`: `loop0/loop0p1`) has its file on the
    // device it is in.
    let backing = [Some(sys), sys.parent()]
        .into_iter()
        .flatten()
        .map(|d| read(&d.join("loop/backing_file")))
        .find(|b| !b.is_empty())
        .unwrap_or_default();
    if !backing.is_empty() {
        return file(Path::new(&backing));
    }
    std::fs::read_dir(sys.join("slaves")).is_ok_and(|dir| {
        dir.flatten().any(|e| std::fs::canonicalize(e.path()).is_ok_and(|s| block_may_vanish(&s, depth + 1, file)))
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

/// Windows: anything but a fixed drive (a network path, a removable or optical drive), and
/// a "fixed" one on an external bus: USB hard drives and SSDs report as fixed, so the
/// disk's bus is asked. Drives mounted into a folder rather than given a letter count too:
/// the file's volume is looked up from its path.
#[cfg(windows)]
pub(crate) fn may_vanish(path: &Path) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        BusType1394, BusTypeMmc, BusTypeSd, BusTypeUsb, CreateFileW, GetDriveTypeW, GetVolumeNameForVolumeMountPointW,
        GetVolumePathNameW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceProperty, IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_DEVICE_DESCRIPTOR,
        STORAGE_PROPERTY_QUERY,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    const DRIVE_FIXED: u32 = 3;

    let Ok(p) = std::fs::canonicalize(path) else { return true };
    // `\\?\C:\…` to `C:\…`; a `\\?\UNC\…` path is a network share.
    let s = p.to_string_lossy();
    let Some(plain) = s.strip_prefix(r"\\?\").filter(|r| r.as_bytes().get(1) == Some(&b':')) else { return true };
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let until_nul = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
    let mut buf = [0u16; 1024];
    // SAFETY: NUL-terminated inputs and buffers of the lengths given, outliving each call.
    unsafe {
        // The volume's mount point: `C:\`, or the folder a drive is mounted into.
        if GetVolumePathNameW(wide(plain).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) == 0 {
            return true;
        }
        let root = until_nul(&buf);
        if GetDriveTypeW(wide(&root).as_ptr()) != DRIVE_FIXED {
            return true;
        }
        // `\\?\Volume{…}\`; without the last `\` it names the volume's device.
        if GetVolumeNameForVolumeMountPointW(wide(&root).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) == 0 {
            return true;
        }
        let volume = until_nul(&buf);
        // No access asked: enough to query the device, and needs no administrator.
        let h = CreateFileW(
            wide(volume.trim_end_matches('\\')).as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return true;
        }
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        // The descriptor's fixed part, then its strings; room for both, aligned for it.
        let mut out = [0u64; 128];
        let mut got = 0u32;
        let ok = DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            std::ptr::from_ref(&query).cast(),
            std::mem::size_of_val(&query) as u32,
            out.as_mut_ptr().cast(),
            std::mem::size_of_val(&out) as u32,
            &mut got,
            std::ptr::null_mut(),
        );
        CloseHandle(h);
        if ok == 0 || (got as usize) < std::mem::size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
            return true;
        }
        let d = &*out.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>();
        d.RemovableMedia || matches!(d.BusType, BusTypeUsb | BusType1394 | BusTypeSd | BusTypeMmc)
    }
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

    /// Block devices in a made-up sysfs tree: a disk behind an external PCIe port, an
    /// internal one, a LUKS volume on each, and loop devices whose files the caller judges.
    #[test]
    #[cfg(unix)]
    fn block_devices_in_sysfs() {
        let root = std::env::temp_dir().join(format!("strake-sysfs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mk = |p: &str, files: &[(&str, &str)]| {
            let d = root.join(p);
            std::fs::create_dir_all(&d).unwrap();
            for (f, v) in files {
                std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap();
                std::fs::write(d.join(f), v).unwrap();
            }
            d
        };
        let tb = "pci/0000:00:07.0/0000:3b:00.0";
        mk(tb, &[("removable", "removable\n")]);
        let ext = mk(&format!("{tb}/nvme/nvme0/nvme0n1/nvme0n1p1"), &[("removable", "0\n")]);
        mk("pci/0000:00:1d.0", &[("removable", "fixed\n")]);
        let int = mk("pci/0000:00:1d.0/nvme/nvme1/nvme1n1/nvme1n1p2", &[("removable", "0\n")]);
        let luks = |name: &str, under: &Path| {
            let d = mk(&format!("virtual/block/{name}"), &[("removable", "0\n")]);
            std::fs::create_dir_all(d.join("slaves")).unwrap();
            std::os::unix::fs::symlink(under, d.join("slaves/part")).unwrap();
            d
        };
        let (luks_ext, luks_int) = (luks("dm-0", &ext), luks("dm-1", &int));
        let loop0 = mk("virtual/block/loop0", &[("loop/backing_file", "/media/usb/disk.img\n")]);
        let loop1 = mk("virtual/block/loop1", &[("loop/backing_file", "/home/u/disk.img\n")]);
        let (loop0p1, loop1p1) = (mk("virtual/block/loop0/loop0p1", &[]), mk("virtual/block/loop1/loop1p1", &[]));

        let file = |f: &Path| f.starts_with("/media");
        let at = |d: &Path| block_may_vanish(d, 0, &file);
        assert!(at(&ext), "behind an external port");
        assert!(!at(&int), "inside the machine");
        assert!(at(&luks_ext) && !at(&luks_int), "a volume on each");
        assert!(at(&loop0) && !at(&loop1), "loop devices go by their files");
        assert!(at(&loop0p1) && !at(&loop1p1), "and their partitions by the device's file");
        std::fs::remove_dir_all(&root).unwrap();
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
