//! What the computer has.

/// The memory of this computer in MiB, if the system tells.
///
/// Rounded up to whole GiB: systems count what is left after the firmware
/// and themselves took a little, so 16 GB would read as 15.6.
pub fn computer_memory_mb() -> Option<u32> {
    whole_gb(memory_bytes()?)
}

fn whole_gb(bytes: u64) -> Option<u32> {
    let gb = u32::try_from(bytes.div_ceil(1024 * 1024 * 1024)).ok()?;
    gb.checked_mul(1024).filter(|mb| *mb > 0)
}

#[cfg(unix)]
fn memory_bytes() -> Option<u64> {
    // SAFETY: both only read a number.
    let (pages, size) = unsafe {
        (
            libc::sysconf(libc::_SC_PHYS_PAGES),
            libc::sysconf(libc::_SC_PAGESIZE),
        )
    };
    u64::try_from(pages)
        .ok()?
        .checked_mul(u64::try_from(size).ok()?)
}

#[cfg(windows)]
fn memory_bytes() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `status` is of the size it says.
    let done = unsafe { GlobalMemoryStatusEx(&mut status) };
    (done != 0).then_some(status.ullTotalPhys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_has_memory() {
        let mb = computer_memory_mb().unwrap();
        assert!(mb >= 1024 && mb % 1024 == 0, "{mb}");
    }

    #[test]
    fn what_the_system_keeps_is_added_back() {
        assert_eq!(whole_gb(16_724_672_512), Some(16 * 1024));
        assert_eq!(whole_gb(8 << 30), Some(8 * 1024));
        assert_eq!(whole_gb(0), None);
        assert_eq!(whole_gb(u64::MAX), None);
    }
}
