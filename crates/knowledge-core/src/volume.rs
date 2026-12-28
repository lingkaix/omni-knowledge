//! Durable filesystem volume identity shared by History bindings and Storage records.
//!
//! On Linux btrfs, `st_dev` is dynamically assigned per mount and can change across reboots, while
//! `fstatvfs().f_fsid` combines the persistent filesystem UUID and subvolume object ID. Stored
//! records use `f_fsid` on btrfs and raw `st_dev` on every other filesystem; within-command checks
//! continue to compare raw `st_dev`.

use rustix::fs::{Mode, OFlags, open};
use std::{fs::File, io, os::unix::fs::MetadataExt, path::Path};

#[cfg(target_os = "linux")]
const BTRFS_SUPER_MAGIC: u64 = 0x9123_683e;

/// Durable volume and inode identity observed from one held open descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumeIdentity {
    /// Stable volume identifier: `fstatvfs().f_fsid` on Linux btrfs, native `st_dev` otherwise.
    pub device: u64,
    /// Native inode number.
    pub inode: u64,
    /// Whether this opened descriptor resides on a Linux btrfs filesystem.
    pub btrfs: bool,
}

#[cfg(feature = "test-volume-observer")]
type VolumeHook = dyn Fn(&File) -> io::Result<VolumeIdentity> + Send + Sync;

#[cfg(feature = "test-volume-observer")]
static OBSERVER: std::sync::RwLock<Option<std::sync::Arc<VolumeHook>>> =
    std::sync::RwLock::new(None);

/// Test-only guard that restores the real OS volume observer on drop.
#[cfg(feature = "test-volume-observer")]
pub struct TestObserverGuard {
    previous: Option<std::sync::Arc<VolumeHook>>,
}

#[cfg(feature = "test-volume-observer")]
impl Drop for TestObserverGuard {
    fn drop(&mut self) {
        if let Ok(mut slot) = OBSERVER.write() {
            *slot = self.previous.take();
        }
    }
}

/// Replace the volume observer for deterministic reboot/snapshot tests; never compiled in releases.
#[cfg(feature = "test-volume-observer")]
pub fn install_test_observer<F>(hook: F) -> TestObserverGuard
where
    F: Fn(&File) -> io::Result<VolumeIdentity> + Send + Sync + 'static,
{
    let mut slot = OBSERVER.write().expect("test observer lock poisoned");
    let previous = slot.replace(std::sync::Arc::new(hook));
    TestObserverGuard { previous }
}

/// Observe durable volume identity directly from an already-open descriptor.
pub fn durable_identity(file: &File) -> io::Result<VolumeIdentity> {
    #[cfg(feature = "test-volume-observer")]
    if let Some(hook) = OBSERVER.read().ok().and_then(|slot| slot.clone()) {
        return hook(file);
    }
    os_durable_identity(file)
}

/// Observe durable volume identity using real OS syscalls, bypassing any test hook.
pub fn os_durable_identity(file: &File) -> io::Result<VolumeIdentity> {
    let meta = file.metadata()?;
    #[cfg(target_os = "linux")]
    {
        let fs = rustix::fs::fstatfs(file).map_err(io::Error::from)?;
        if fs.f_type as u64 == BTRFS_SUPER_MAGIC {
            let vfs = rustix::fs::fstatvfs(file).map_err(io::Error::from)?;
            if vfs.f_fsid == 0 {
                return Err(io::Error::other("btrfs volume identity unavailable"));
            }
            return Ok(VolumeIdentity {
                device: vfs.f_fsid,
                inode: meta.ino(),
                btrfs: true,
            });
        }
    }
    Ok(VolumeIdentity {
        device: meta.dev(),
        inode: meta.ino(),
        btrfs: false,
    })
}

/// Open a directory without following a leaf symlink and observe its durable volume identity.
pub fn durable_directory_identity(path: &Path) -> io::Result<VolumeIdentity> {
    let fd = open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)?;
    let file = File::from(fd);
    let meta = file.metadata()?;
    if !meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a directory",
        ));
    }
    durable_identity(&file)
}
