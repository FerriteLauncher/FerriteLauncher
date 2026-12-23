//! The time of day where the computer is.

/// `HH:mm:ss` of `millis` (milliseconds since the Unix epoch) in the
/// computer's time zone, or in UTC when the system cannot say.
pub fn time_of_day(millis: i64) -> String {
    let seconds = millis.div_euclid(1000);
    let (h, m, s) = local(seconds).unwrap_or_else(|| utc(seconds));
    format!("{h:02}:{m:02}:{s:02}")
}

fn utc(seconds: i64) -> (i64, i64, i64) {
    let day = seconds.rem_euclid(24 * 60 * 60);
    (day / 3600, day / 60 % 60, day % 60)
}

#[cfg(unix)]
fn local(seconds: i64) -> Option<(i64, i64, i64)> {
    let time = libc::time_t::try_from(seconds).ok()?;
    let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both pointers are valid for the call, and `tm` is read only
    // when localtime_r says that it filled it in.
    let tm = unsafe {
        if libc::localtime_r(&time, tm.as_mut_ptr()).is_null() {
            return None;
        }
        tm.assume_init()
    };
    Some((tm.tm_hour.into(), tm.tm_min.into(), tm.tm_sec.into()))
}

#[cfg(windows)]
fn local(seconds: i64) -> Option<(i64, i64, i64)> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

    /// Seconds from 1601, where Windows counts from, to 1970.
    const EPOCH: i64 = 11_644_473_600;
    let ticks = u64::try_from(seconds.checked_add(EPOCH)?.checked_mul(10_000_000)?).ok()?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: every pointer is valid for its call; a null time zone means
    // the current one.
    let done = unsafe {
        FileTimeToSystemTime(&file_time, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
    };
    done.then(|| {
        (
            local.wHour.into(),
            local.wMinute.into(),
            local.wSecond.into(),
        )
    })
}

#[cfg(not(any(unix, windows)))]
fn local(_seconds: i64) -> Option<(i64, i64, i64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_time_of_day() {
        assert_eq!(utc(1_700_000_000), (22, 13, 20));
        assert_eq!(utc(-1), (23, 59, 59));
    }

    #[test]
    fn local_time_differs_from_utc_by_a_time_zone() {
        let seconds = 1_700_000_000;
        let (h, m, s) = local(seconds).unwrap();
        let (uh, um, us) = utc(seconds);
        // Time zones are whole quarters of an hour apart.
        let apart = (h * 3600 + m * 60 + s) - (uh * 3600 + um * 60 + us);
        assert_eq!(apart % (15 * 60), 0);
        assert_eq!(
            time_of_day(seconds * 1000 + 999),
            format!("{h:02}:{m:02}:{s:02}")
        );
    }
}
