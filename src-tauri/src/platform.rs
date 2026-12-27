use crate::model::{Disk, FileItem, Options, Stamp};
#[cfg(windows)]
use std::os::windows::{
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io,
    path::{Path, PathBuf},
};
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::*;

pub(crate) fn display_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(tail) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{tail}")
    } else {
        raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
    }
}

/// A path read from an archive must be an absolute file-system path. Reject
/// traversal and device names before any I/O, even for a missing saved file.
pub(crate) fn archive_path(raw: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(display_path(Path::new(raw)));
    if !path.is_absolute()
        || raw.contains('\0')
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("存档内含无效或越界的路径".into());
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(), Some(Component::Prefix(p)) if
            matches!(p.kind(), Prefix::Disk(_) | Prefix::UNC(_, _)))
            || path.components().any(|c| {
                matches!(c, Component::Normal(s) if s.to_string_lossy().contains([':', '*', '?']))
            })
        {
            return Err("存档内含不支持的设备或文件路径".into());
        }
    }
    Ok(path)
}

#[cfg(windows)]
pub(crate) fn special_attrs(attrs: u32) -> bool {
    attrs
        & (FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_SYSTEM
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
            | FILE_ATTRIBUTE_RECALL_ON_OPEN)
        != 0
}
pub(crate) fn special(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        special_attrs(m.file_attributes())
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}
pub(crate) fn protected(path: &Path) -> bool {
    const NAMES: &[&str] = &[
        "windows",
        "system volume information",
        "$recycle.bin",
        "recycler",
        "program files",
        "program files (x86)",
        "programdata",
        "boot",
        "recovery",
        "$windows.~bt",
        "windows.old",
        "bootmgr",
        "pagefile.sys",
        "swapfile.sys",
        "hiberfil.sys",
        "ntldr",
        "ntuser.dat",
        "desktop.ini",
    ];
    path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|name| NAMES.iter().any(|n| n.eq_ignore_ascii_case(name)))
    })
}
#[cfg(not(windows))]
pub(crate) fn mtime(m: &Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as u64)
}
#[cfg(windows)]
pub(crate) fn millis_from_mtime(mtime: u64) -> i64 {
    (mtime as i64 - 116_444_736_000_000_000) / 10_000
}
#[cfg(not(windows))]
pub(crate) fn millis(m: &Metadata) -> i64 {
    (mtime(m) / 1_000_000) as i64
}

#[cfg(windows)]
pub(crate) fn stamp(f: &File, size: u64, modified: u64) -> Result<Stamp, String> {
    let mut id = BY_HANDLE_FILE_INFORMATION::default();
    // Single handle query replaces both f.metadata() and the duplicate GetFileInformationByHandle call.
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut id) } == 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    let is_dir_or_dev =
        id.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_DEVICE) != 0;
    let file_size = ((id.nFileSizeHigh as u64) << 32) | (id.nFileSizeLow as u64);
    let last_write = ((id.ftLastWriteTime.dwHighDateTime as u64) << 32)
        | (id.ftLastWriteTime.dwLowDateTime as u64);
    if is_dir_or_dev
        || special_attrs(id.dwFileAttributes)
        || file_size != size
        || last_write != modified
    {
        return Err("文件已变化，或属于受保护的文件".into());
    }
    if id.nNumberOfLinks != 1 {
        return Err("硬链接或无法确认链接数，已保护".into());
    }
    let mut basic = FILE_BASIC_INFO::default();
    // Buffer is initialized, sized for FILE_BASIC_INFO and written synchronously.
    if unsafe {
        GetFileInformationByHandleEx(
            f.as_raw_handle(),
            FileBasicInfo,
            (&mut basic as *mut FILE_BASIC_INFO).cast(),
            std::mem::size_of_val(&basic) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().to_string());
    }
    Ok(Stamp {
        mtime: modified,
        identity: format!(
            "{}:{:08x}{:08x}:{}:{}",
            id.dwVolumeSerialNumber,
            id.nFileIndexHigh,
            id.nFileIndexLow,
            basic.CreationTime,
            basic.ChangeTime
        ),
    })
}
#[cfg(unix)]
fn identity(f: &File) -> io::Result<String> {
    use std::os::unix::fs::MetadataExt;
    let m = f.metadata()?;
    if m.nlink() != 1 {
        return Err(io::Error::other("硬链接，已保护"));
    }
    Ok(format!(
        "{}:{}:{}:{}",
        m.dev(),
        m.ino(),
        m.ctime(),
        m.ctime_nsec()
    ))
}
#[cfg(not(windows))]
pub(crate) fn stamp(f: &File, size: u64, modified: u64) -> Result<Stamp, String> {
    let m = f.metadata().map_err(|e| e.to_string())?;
    if !m.is_file() || special(&m) || m.len() != size || mtime(&m) != modified {
        return Err("文件已变化，或属于受保护的文件".into());
    }
    Ok(Stamp {
        mtime: modified,
        identity: identity(f).map_err(|e| e.to_string())?,
    })
}
#[derive(Clone, Copy)]
pub(crate) enum Access {
    MetaOnly,
    Random,
    Sequential,
}
pub(crate) fn open_access(path: &Path, access: Access) -> Result<File, String> {
    let mut opts = OpenOptions::new();
    #[cfg(windows)]
    {
        match access {
            Access::MetaOnly => {
                // Attribute-only handle validates file identity without triggering content-read filters.
                opts.access_mode(FILE_READ_ATTRIBUTES)
                    .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
            }
            Access::Random => {
                opts.read(true)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_RANDOM_ACCESS);
            }
            Access::Sequential => {
                opts.read(true)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_SEQUENTIAL_SCAN);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = access;
        opts.read(true);
    }
    opts.open(path).map_err(|e| e.to_string())
}
fn open_shared(path: &Path, lock: bool, deny_writes: bool) -> Result<File, String> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_SEQUENTIAL_SCAN);
        // Hold the retained file against writes and deletion during recycling.
        if lock {
            opts.share_mode(FILE_SHARE_READ);
        } else if deny_writes {
            opts.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
        }
    }
    #[cfg(not(windows))]
    let _ = (lock, deny_writes);
    opts.open(path).map_err(|e| e.to_string())
}
pub(crate) fn checked_open(item: &FileItem, lock: bool) -> Result<File, String> {
    let path = Path::new(&item.path);
    let real = path.canonicalize().map_err(|e| e.to_string())?;
    if display_path(&real) != item.path {
        return Err("路径发生变化，已中止".into());
    }
    let f = open_shared(&real, lock, true)?;
    if stamp(&f, item.size, item.stamp.mtime)? != item.stamp {
        return Err("文件已被修改或替换，请重新扫描".into());
    }
    Ok(f)
}
pub(crate) fn safe_target(item: &FileItem) -> Result<(), String> {
    let path = Path::new(&item.path);
    if protected(path) {
        return Err("系统位置受保护".into());
    }
    for ancestor in path.ancestors() {
        if ancestor.parent().is_none() {
            break;
        }
        let meta = fs::symlink_metadata(ancestor).map_err(|e| e.to_string())?;
        if special(&meta) || (path == ancestor && meta.permissions().readonly()) {
            return Err("系统、链接、离线或只读文件受保护".into());
        }
    }
    Ok(())
}

#[cfg(windows)]
fn is_ssd(root: &Path) -> Option<bool> {
    use windows_sys::Win32::System::{Ioctl::*, IO::DeviceIoControl};
    let path = display_path(root);
    let drive = path.as_bytes();
    if drive.get(1) != Some(&b':') || !drive[0].is_ascii_alphabetic() {
        return None;
    }
    let volume = OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(format!(r"\\.\{}:", drive[0] as char))
        .ok()?;
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut info = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    let mut returned = 0;
    // Read-only storage property query on the explicitly selected volume.
    let ok = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&query as *const STORAGE_PROPERTY_QUERY).cast(),
            std::mem::size_of_val(&query) as u32,
            (&mut info as *mut DEVICE_SEEK_PENALTY_DESCRIPTOR).cast(),
            std::mem::size_of_val(&info) as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 || returned < 9 {
        None
    } else {
        Some(!info.IncursSeekPenalty)
    }
}
#[cfg(not(windows))]
fn is_ssd(_: &Path) -> Option<bool> {
    None
}

pub(crate) fn concurrency(options: &Options, roots: &[PathBuf]) -> (Disk, usize) {
    let disk = match options.disk {
        Disk::Auto if roots.iter().all(|p| is_ssd(p) == Some(true)) => Disk::Ssd,
        Disk::Auto => Disk::Hdd,
        d => d,
    };
    let workers = match (disk, options.workers) {
        (Disk::Hdd, _) => 1,
        (_, 0) => std::thread::available_parallelism()
            .map_or(4, usize::from)
            .clamp(2, 8),
        (_, n) => n.clamp(1, 32),
    };
    (disk, workers)
}
