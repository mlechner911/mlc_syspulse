//! Used and total swap space in bytes.

/// (used, total); total 0 = no swap. None if it cannot be read.
#[cfg(not(windows))]
pub fn usage() -> Option<(u64, u64)> {
    use sysinfo::{MemoryRefreshKind, System};
    let mut sys = System::new();
    sys.refresh_memory_specifics(MemoryRefreshKind::nothing().with_swap());
    Some((sys.used_swap(), sys.total_swap()))
}

/// (used, total) over all page files; total 0 = no page file. None if it cannot be
/// read. `sysinfo` only offers committed memory minus RAM here, which stays 0 on
/// machines with plenty of RAM although the page file is in use.
#[cfg(windows)]
pub fn usage() -> Option<(u64, u64)> {
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{BOOL, TRUE};
    use windows::Win32::System::ProcessStatus::{
        K32EnumPageFilesW, K32GetPerformanceInfo, ENUM_PAGE_FILE_INFORMATION,
        PERFORMANCE_INFORMATION,
    };

    /// Adds the pages of one page file to the (used, total) behind `sums`.
    unsafe extern "system" fn add(
        sums: *mut c_void,
        info: *mut ENUM_PAGE_FILE_INFORMATION,
        _name: PCWSTR,
    ) -> BOOL {
        let sums = &mut *sums.cast::<(u64, u64)>();
        sums.0 += (*info).TotalInUse as u64;
        sums.1 += (*info).TotalSize as u64;
        TRUE
    }

    let size = std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32;
    let mut perf = PERFORMANCE_INFORMATION {
        cb: size,
        ..Default::default()
    };
    let mut pages = (0u64, 0u64);
    unsafe {
        K32GetPerformanceInfo(&mut perf, size).ok().ok()?;
        K32EnumPageFilesW(Some(add), std::ptr::from_mut(&mut pages).cast())
            .ok()
            .ok()?;
    }
    let page_size = perf.PageSize as u64;
    Some((pages.0 * page_size, pages.1 * page_size))
}

#[cfg(test)]
mod tests {
    #[test]
    fn used_swap_is_within_total() {
        let (used, total) = super::usage().unwrap();
        assert!(used <= total, "{used} > {total}");
    }
}
