//! Free disk space checks: downloads pause when the data drive has less than
//! [`MIN_FREE`] left.

use std::path::Path;

/// Downloads pause below this much free space (2 GiB; 500 MiB on a phone).
#[cfg(not(target_os = "android"))]
pub const MIN_FREE: u64 = 2 * 1024 * 1024 * 1024;
#[cfg(target_os = "android")]
pub const MIN_FREE: u64 = 500 * 1024 * 1024;

/// Bytes available to the current user on the volume holding `path`. The path itself
/// may not exist yet; its nearest existing ancestor is queried.
pub fn free_bytes(path: &Path) -> std::io::Result<u64> {
    let existing = path
        .ancestors()
        .find(|p| !p.as_os_str().is_empty() && p.exists())
        .ok_or_else(|| std::io::Error::new(
                std::io::ErrorKind::NotFound,
                mixtape_core::tr("path not found", "шлях не знайдено", "путь не найден"),
            ))?;
    imp::free_bytes(existing)
}

/// True when the volume holding `path` has less than [`MIN_FREE`] available. Errors
/// count as "enough space" so a failed check never blocks downloads.
pub fn low_space(path: &Path) -> bool {
    free_bytes(path).is_ok_and(|n| n < MIN_FREE)
}

#[cfg(windows)]
mod imp {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows::core::PCWSTR;

    pub fn free_bytes(path: &Path) -> std::io::Result<u64> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let mut available = 0u64;
        // SAFETY: `wide` is NUL-terminated and outlives the call; the out pointer is valid.
        unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut available), None, None) }
            .map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?;
        Ok(available)
    }
}

#[cfg(unix)]
mod imp {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    pub fn free_bytes(path: &Path) -> std::io::Result<u64> {
        let c_path = CString::new(path.as_os_str().as_bytes())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        // SAFETY: an all-zero `statvfs` is a valid out buffer; `c_path` is NUL-terminated and
        // outlives the call.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // `f_bavail` is what an unprivileged user may use; `f_frsize` is its unit. The field
        // widths differ between targets, hence the casts.
        #[allow(clippy::unnecessary_cast)]
        Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
    }
}

#[cfg(not(any(windows, unix)))]
mod imp {
    use std::path::Path;

    pub fn free_bytes(_path: &Path) -> std::io::Result<u64> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            mixtape_core::tr("Windows only", "лише Windows", "только Windows"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(windows, unix))]
    #[test]
    fn temp_dir_has_free_space() {
        let dir = tempfile::tempdir().unwrap();
        assert!(free_bytes(dir.path()).unwrap() > 0);
        // A missing subfolder resolves to its existing parent.
        assert!(free_bytes(&dir.path().join("a/b/c.webm")).unwrap() > 0);
    }

    #[cfg(any(windows, unix))]
    #[test]
    fn missing_deep_path_uses_nearest_existing_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let deep = dir.path().join("x/y/z/w");
        assert_eq!(
            free_bytes(&deep).is_ok(),
            free_bytes(dir.path()).is_ok(),
            "a missing tail must not change the outcome"
        );
    }

    #[test]
    fn relative_path_with_no_existing_part_is_not_found() {
        // An empty path has no usable ancestor at all.
        let err = free_bytes(Path::new("")).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn unix_statvfs_reports_error_for_a_missing_path() {
        let dir = tempfile::tempdir().unwrap();
        let err = imp::free_bytes(&dir.path().join("missing")).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn unix_statvfs_agrees_with_low_space() {
        let dir = tempfile::tempdir().unwrap();
        let free = free_bytes(dir.path()).unwrap();
        assert_eq!(low_space(dir.path()), free < MIN_FREE);
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn min_free_is_two_gib() {
        assert_eq!(MIN_FREE, 2_147_483_648);
    }

    #[cfg(target_os = "android")]
    #[test]
    fn min_free_is_500_mib_on_android() {
        assert_eq!(MIN_FREE, 500 * 1024 * 1024);
    }
}
