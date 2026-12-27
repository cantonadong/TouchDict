//! Calendar days in the user's time zone.
use windows::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::{
        SystemInformation::GetLocalTime,
        Time::{FileTimeToSystemTime, SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime},
    },
};
use windows::core::Result;

const SECOND: u64 = 10_000_000;
/// Seconds between the FILETIME epoch (1601) and the Unix one.
const EPOCH: u64 = 11_644_473_600;

fn ticks(time: &SYSTEMTIME) -> Result<u64> {
    let mut file = FILETIME::default();
    unsafe { SystemTimeToFileTime(time, &mut file)? };
    Ok((file.dwHighDateTime as u64) << 32 | file.dwLowDateTime as u64)
}
/// Unix time at which the last `days` calendar days began, today being the last of them.
pub fn start_of(days: u64) -> Result<u64> {
    unsafe {
        let now = GetLocalTime();
        let today = SYSTEMTIME { wHour: 0, wMinute: 0, wSecond: 0, wMilliseconds: 0, ..now };
        let first = ticks(&today)? - days.saturating_sub(1) * 86_400 * SECOND;
        let first = FILETIME { dwLowDateTime: first as u32, dwHighDateTime: (first >> 32) as u32 };
        let (mut local, mut utc) = (SYSTEMTIME::default(), SYSTEMTIME::default());
        FileTimeToSystemTime(&first, &mut local)?;
        // Applies the daylight saving rule of that day, not today's.
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc)?;
        Ok((ticks(&utc)? / SECOND).saturating_sub(EPOCH))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_begin_at_local_midnight() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let (today, week) = (start_of(1).unwrap(), start_of(7).unwrap());
        assert!(today <= now && now - today <= 25 * 3600);
        // Six days earlier, give or take a daylight saving change.
        assert!((today - week).abs_diff(6 * 86_400) <= 3600);
    }
}
