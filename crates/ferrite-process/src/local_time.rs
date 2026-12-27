//! The time where the computer is.

/// `HH:mm:ss` of `millis` (milliseconds since the Unix epoch) in the
/// computer's time zone, or in UTC when the system cannot say.
pub fn time_of_day(millis: i64) -> String {
    let seconds = millis.div_euclid(1000);
    let (h, m, s) = local(seconds).map_or_else(|| utc(seconds), |t| t.of_day);
    format!("{h:02}:{m:02}:{s:02}")
}

/// `yyyy-MM-dd` and `HH:mm` of the same, or `None` when the system cannot
/// say.
pub fn day_and_time(millis: i64) -> Option<(String, String)> {
    let time = local(millis.div_euclid(1000))?;
    let ((year, month, day), (h, m, _)) = (time.day, time.of_day);
    Some((
        format!("{year:04}-{month:02}-{day:02}"),
        format!("{h:02}:{m:02}"),
    ))
}

struct Local {
    /// Year, month and day of the month, both from 1 on.
    day: (i64, i64, i64),
    /// Hours, minutes and seconds.
    of_day: (i64, i64, i64),
}

fn utc(seconds: i64) -> (i64, i64, i64) {
    let day = seconds.rem_euclid(24 * 60 * 60);
    (day / 3600, day / 60 % 60, day % 60)
}

#[cfg(unix)]
fn local(seconds: i64) -> Option<Local> {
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
    Some(Local {
        day: (
            i64::from(tm.tm_year) + 1900,
            i64::from(tm.tm_mon) + 1,
            tm.tm_mday.into(),
        ),
        of_day: (tm.tm_hour.into(), tm.tm_min.into(), tm.tm_sec.into()),
    })
}

#[cfg(windows)]
fn local(seconds: i64) -> Option<Local> {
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
    done.then(|| Local {
        day: (local.wYear.into(), local.wMonth.into(), local.wDay.into()),
        of_day: (
            local.wHour.into(),
            local.wMinute.into(),
            local.wSecond.into(),
        ),
    })
}

#[cfg(not(any(unix, windows)))]
fn local(_seconds: i64) -> Option<Local> {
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
        let (h, m, s) = local(seconds).unwrap().of_day;
        let (uh, um, us) = utc(seconds);
        // Time zones are whole quarters of an hour apart.
        let apart = (h * 3600 + m * 60 + s) - (uh * 3600 + um * 60 + us);
        assert_eq!(apart % (15 * 60), 0);
        assert_eq!(
            time_of_day(seconds * 1000 + 999),
            format!("{h:02}:{m:02}:{s:02}")
        );
        // Far enough from midnight in most places, and a day apart at most.
        let (day, time) = day_and_time(seconds * 1000).unwrap();
        assert!(
            ["2023-11-14", "2023-11-15"].contains(&day.as_str()),
            "{day}"
        );
        assert_eq!(time, format!("{h:02}:{m:02}"));
    }
}
