//! What a directory takes on disk, and how much of that is its own.
//!
//! A workspace starts as clones of its project's seed (`sandbox::seed`), and a
//! clone shares its blocks with what it was made of until one of them is
//! written. So the size of a directory's files says little about what
//! removing it gives back: a workspace of 50 GB may hold 100 MB of its own.
//! [`held`] answers both, the second from what APFS reports of each file
//! (`ATTR_CMNEXT_PRIVATESIZE`).
//!
//! Known limits: a file with several hard links is counted once per link it
//! has under the directory, and where a file system cannot tell what is
//! shared (everywhere but macOS) all of a file counts as its own.

use std::io;
use std::path::Path;

use serde::Serialize;

/// What the files under a directory take on disk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Held {
    /// The blocks allocated to them, a block shared with another file counted
    /// in full.
    pub allocated_bytes: u64,
    /// The blocks no other file shares: what removing them gives back.
    pub own_bytes: u64,
}

impl std::ops::AddAssign for Held {
    fn add_assign(&mut self, other: Self) {
        self.allocated_bytes += other.allocated_bytes;
        self.own_bytes += other.own_bytes;
    }
}

/// A volume's capacity, and what of it is free to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Volume {
    pub free_bytes: u64,
    pub total_bytes: u64,
}

/// What is under `dir` takes, following no link. A directory that is not
/// there holds nothing; one that goes or cannot be read on the way is left
/// out, since what is measured may be written meanwhile. Blocking: seconds
/// for a tree of a few hundred thousand files.
pub fn held(dir: &Path) -> io::Result<Held> {
    match std::fs::symlink_metadata(dir) {
        Ok(entry) if entry.is_dir() => imp::held(dir),
        Ok(_) => Ok(Held::default()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Held::default()),
        Err(e) => Err(e),
    }
}

/// The volume `path` is on.
// What `statvfs` counts in is 32 bits wide on macOS and 64 on Linux.
#[allow(clippy::useless_conversion)]
pub fn volume(path: &Path) -> io::Result<Volume> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<nix::libc::statvfs>::uninit();
    // SAFETY: `path` is a NUL-terminated string and `stat` is room for one
    // `statvfs`, which the call fills when it answers 0.
    let stat = unsafe {
        if nix::libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        stat.assume_init()
    };
    let block = u64::from(stat.f_frsize);
    Ok(Volume {
        free_bytes: u64::from(stat.f_bavail).saturating_mul(block),
        total_bytes: u64::from(stat.f_blocks).saturating_mul(block),
    })
}

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{CStr, CString};
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use nix::libc;

    use super::Held;

    // <sys/attr.h> and <sys/vnode.h>; the libc crate has no names for them.
    const ATTR_CMN_ERROR: libc::attrgroup_t = 0x2000_0000;
    const VDIR: u32 = 2;

    /// Room for a few hundred entries a call.
    const ENTRIES_BYTES: usize = 128 * 1024;

    const OPEN_DIR: libc::c_int =
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

    pub(super) fn held(dir: &Path) -> io::Result<Held> {
        let path = CString::new(dir.as_os_str().as_bytes())?;
        let dir = open(libc::AT_FDCWD, &path)?;
        let mut held = Held::default();
        add_held(&dir, &mut vec![0; ENTRIES_BYTES], &mut held);
        Ok(held)
    }

    /// Opens the directory `name` in `parent`, never through a link, so a
    /// directory swapped for a link while its tree is read leads nowhere.
    fn open(parent: libc::c_int, name: &CStr) -> io::Result<OwnedFd> {
        // SAFETY: `name` is NUL-terminated, and a descriptor the call answers
        // is open and owned by nothing else.
        unsafe {
            let fd = libc::openat(parent, name.as_ptr(), OPEN_DIR);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(OwnedFd::from_raw_fd(fd))
        }
    }

    /// Adds to `held` what is under `dir`. `entries` is scratch room, free
    /// again once the entries of `dir` itself are read.
    fn add_held(dir: &OwnedFd, entries: &mut Vec<u8>, held: &mut Held) {
        let mut wanted = libc::attrlist {
            bitmapcount: libc::ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: libc::ATTR_CMN_RETURNED_ATTRS
                | libc::ATTR_CMN_NAME
                | ATTR_CMN_ERROR
                | libc::ATTR_CMN_OBJTYPE,
            volattr: 0,
            dirattr: 0,
            fileattr: libc::ATTR_FILE_ALLOCSIZE,
            forkattr: libc::ATTR_CMNEXT_PRIVATESIZE,
        };
        let mut subdirs = Vec::new();
        loop {
            // SAFETY: `wanted` is an `attrlist`, and `entries` is writable
            // for the length given.
            let count = unsafe {
                libc::getattrlistbulk(
                    dir.as_raw_fd(),
                    std::ptr::from_mut(&mut wanted).cast(),
                    entries.as_mut_ptr().cast(),
                    entries.len(),
                    u64::from(libc::FSOPT_ATTR_CMN_EXTENDED),
                )
            };
            if count <= 0 {
                break;
            }
            let mut rest = entries.as_slice();
            for _ in 0..count {
                let Some((entry, after)) = Entry::read(rest) else {
                    break;
                };
                rest = after;
                held.allocated_bytes += entry.allocated_bytes;
                held.own_bytes += entry.own_bytes;
                if let Some(name) = entry.subdir {
                    subdirs.push(name);
                }
            }
        }
        for name in subdirs {
            if let Ok(subdir) = open(dir.as_raw_fd(), &name) {
                add_held(&subdir, entries, held);
            }
        }
    }

    /// What one entry of a `getattrlistbulk` answer says.
    struct Entry {
        allocated_bytes: u64,
        own_bytes: u64,
        /// Its name, when it is a directory.
        subdir: Option<CString>,
    }

    impl Entry {
        /// The first entry in `entries` and what follows it. An entry holds
        /// its length, the attributes it returns, then those attributes in
        /// the order of their groups and bits (getattrlist(2)).
        fn read(entries: &[u8]) -> Option<(Entry, &[u8])> {
            let length = u32_at(entries, 0)? as usize;
            let (entry, after) = (entries.get(..length)?, entries.get(length..)?);
            let (common, file, fork) = (u32_at(entry, 4)?, u32_at(entry, 16)?, u32_at(entry, 20)?);
            let mut at = 24;
            let mut failed = false;
            if common & ATTR_CMN_ERROR != 0 {
                failed = u32_at(entry, at)? != 0;
                at += 4;
            }
            let mut name = None;
            if common & libc::ATTR_CMN_NAME != 0 {
                // An offset from the reference itself, and a length that
                // counts the NUL.
                let start = at.checked_add_signed(i32_at(entry, at)? as isize)?;
                let end = start.checked_add(u32_at(entry, at + 4)? as usize)?;
                name = CStr::from_bytes_until_nul(entry.get(start..end)?).ok();
                at += 8;
            }
            let mut is_dir = false;
            if common & libc::ATTR_CMN_OBJTYPE != 0 {
                is_dir = u32_at(entry, at)? == VDIR;
                at += 4;
            }
            let mut size = |returned: bool| {
                let bytes = returned.then(|| u64_at(entry, at)).flatten();
                at += if returned { 8 } else { 0 };
                bytes.unwrap_or(0)
            };
            let allocated_bytes = size(file & libc::ATTR_FILE_ALLOCSIZE != 0);
            // A file system that cannot tell what is shared returns no
            // private size: all of the file is its own there.
            let knows_shared = fork & libc::ATTR_CMNEXT_PRIVATESIZE != 0;
            let private_bytes = size(knows_shared);
            let own_bytes = if knows_shared {
                private_bytes
            } else {
                allocated_bytes
            };
            let entry = Entry {
                allocated_bytes: if failed { 0 } else { allocated_bytes },
                own_bytes: if failed { 0 } else { own_bytes },
                subdir: name.filter(|_| is_dir && !failed).map(CStr::to_owned),
            };
            Some((entry, after))
        }
    }

    fn bytes_at<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
        bytes.get(at..at.checked_add(N)?)?.try_into().ok()
    }

    fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
        bytes_at(bytes, at).map(u32::from_ne_bytes)
    }

    fn i32_at(bytes: &[u8], at: usize) -> Option<i32> {
        bytes_at(bytes, at).map(i32::from_ne_bytes)
    }

    fn u64_at(bytes: &[u8], at: usize) -> Option<u64> {
        bytes_at(bytes, at).map(u64::from_ne_bytes)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const VREG: u32 = 1;

        /// One entry as `getattrlistbulk` packs it: a file or a directory
        /// named `name`, allocated `allocated` bytes when it is a file, with
        /// the private size its file system reports, when it reports one.
        fn packed(name: &str, kind: u32, allocated: Option<u64>, private: Option<u64>) -> Vec<u8> {
            let common = libc::ATTR_CMN_NAME | ATTR_CMN_ERROR | libc::ATTR_CMN_OBJTYPE;
            let file = allocated.map_or(0, |_| libc::ATTR_FILE_ALLOCSIZE);
            let fork = private.map_or(0, |_| libc::ATTR_CMNEXT_PRIVATESIZE);
            let sizes = allocated.into_iter().chain(private);
            let sizes: Vec<u8> = sizes.flat_map(u64::to_ne_bytes).collect();
            // After the reference to it: the object type and the sizes.
            let name_offset = 8 + 4 + sizes.len();
            let mut entry = Vec::new();
            for word in [common, 0, 0, file, fork, 0] {
                entry.extend(word.to_ne_bytes());
            }
            entry.extend((name_offset as i32).to_ne_bytes());
            entry.extend((name.len() as u32 + 1).to_ne_bytes());
            entry.extend(kind.to_ne_bytes());
            entry.extend(sizes);
            entry.extend(name.as_bytes());
            entry.push(0);
            let length = (entry.len() + 4) as u32;
            [length.to_ne_bytes().to_vec(), entry].concat()
        }

        #[test]
        fn a_file_owns_its_private_size_or_all_of_it_where_none_is_reported() {
            let entries = [
                packed("cloned.rlib", VREG, Some(4096), Some(0)),
                packed("on-exfat.rlib", VREG, Some(8192), None),
                packed("deps", VDIR, None, None),
            ]
            .concat();

            let (cloned, rest) = Entry::read(&entries).unwrap();
            assert_eq!((cloned.allocated_bytes, cloned.own_bytes), (4096, 0));
            assert!(cloned.subdir.is_none());

            let (unshared, rest) = Entry::read(rest).unwrap();
            assert_eq!((unshared.allocated_bytes, unshared.own_bytes), (8192, 8192));

            let (dir, rest) = Entry::read(rest).unwrap();
            assert_eq!((dir.allocated_bytes, dir.own_bytes), (0, 0));
            assert_eq!(dir.subdir.as_deref(), Some(c"deps"));
            assert!(rest.is_empty());
            assert!(Entry::read(rest).is_none());
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::io;
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    use super::Held;

    pub(super) fn held(dir: &Path) -> io::Result<Held> {
        let mut held = Held::default();
        add_held(dir, &mut held);
        Ok(held)
    }

    fn add_held(dir: &Path, held: &mut Held) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                add_held(&entry.path(), held);
            } else {
                let bytes = metadata.blocks() * 512;
                held.allocated_bytes += bytes;
                held.own_bytes += bytes;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE_BYTES: usize = 1024 * 1024;

    /// A file of [`FILE_BYTES`] at `path`, on disk before this returns, so
    /// its blocks are allocated when it is measured.
    fn write(path: &Path) {
        use std::io::Write;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = std::fs::File::create(path).unwrap();
        file.write_all(&vec![7; FILE_BYTES]).unwrap();
        file.sync_all().unwrap();
    }

    #[test]
    fn a_tree_holds_its_files_at_any_depth_and_nothing_behind_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let (tree, outside) = (dir.path().join("tree"), dir.path().join("outside"));
        write(&tree.join("a.bin"));
        write(&tree.join("deep/er/b.bin"));
        write(&outside.join("c.bin"));
        std::os::unix::fs::symlink(&outside, tree.join("link")).unwrap();

        let held = held(&tree).unwrap();

        let files = 2 * FILE_BYTES as u64;
        assert!(held.allocated_bytes >= files, "{held:?}");
        assert!(held.allocated_bytes < files + FILE_BYTES as u64, "{held:?}");
        assert_eq!(held.own_bytes, held.allocated_bytes);
    }

    #[test]
    fn what_is_not_a_directory_holds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("file"));

        assert_eq!(held(&dir.path().join("missing")).unwrap(), Held::default());
        assert_eq!(held(&dir.path().join("file")).unwrap(), Held::default());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_clone_is_allocated_its_blocks_and_owns_none_until_it_is_written() {
        let dir = tempfile::tempdir().unwrap();
        // A clone goes through no link, and the temporary directory is
        // behind one.
        let dir = dir.path().canonicalize().unwrap();
        let (seed, workspace) = (dir.join("seed"), dir.join("workspace"));
        write(&seed.join("target/lib.rlib"));
        write(&seed.join("target/other.rlib"));
        fletch_box::disks::clone_tree_sharing_blocks(&seed, &workspace).unwrap();

        let shared = held(&workspace).unwrap();
        assert!(
            shared.allocated_bytes >= 2 * FILE_BYTES as u64,
            "{shared:?}"
        );
        assert_eq!(shared.own_bytes, 0);

        write(&workspace.join("target/lib.rlib"));
        let rebuilt = held(&workspace).unwrap();
        assert_eq!(rebuilt.allocated_bytes, shared.allocated_bytes);
        assert!(rebuilt.own_bytes >= FILE_BYTES as u64, "{rebuilt:?}");
        assert!(rebuilt.own_bytes < 2 * FILE_BYTES as u64, "{rebuilt:?}");
    }

    #[test]
    fn a_volume_has_room_and_no_more_free_than_it_holds() {
        let dir = tempfile::tempdir().unwrap();

        let volume = volume(dir.path()).unwrap();

        assert!(volume.total_bytes > 0);
        assert!(volume.free_bytes <= volume.total_bytes);
    }
}
