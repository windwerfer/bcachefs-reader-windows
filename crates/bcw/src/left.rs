// SPDX-License-Identifier: GPL-2.0
//! How the last computer that wrote to a filesystem left it, and what is said
//! of one that was not removed safely.

use bcachefs_kernel::opts::OptsGiven;
use bcachefs_kernel::sb::io::read_super_silent;
use bcachefs_kernel::sb::members::sb_member;
use std::ffi::CString;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Left {
    #[default]
    ShutDown,
    /// Not shut down: what was not flushed is gone, and nothing says what it was.
    InUse,
    /// Besides, a flush is there that is newer than all that is replayed, and is
    /// not whole: the state before it is what is read.
    CutOff,
}

/// The end of a filesystem's last use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LastUse {
    pub left: Left,
    /// When it began, if that can be relied on: seconds since 1970.
    pub mounted: Option<u64>,
    /// When the state that is read was written: seconds since 1970, 0 if not known.
    pub state: u64,
}

/// Whether the state read, of the time @state, is from before the last use, which began at
/// @mounted: nothing of that use is in it, and it need not have begun with it. 0 is not known.
pub fn is_before(state: u64, mounted: u64) -> bool {
    state != 0 && state < mounted
}

/// 2015-01-01, before which there was no bcachefs: a clock that was not set.
const TOO_OLD: u64 = 1_420_070_400;

/// By how much the devices of one mount can differ, in seconds.
const ONE_MOUNT: u64 = 60;

/// When the filesystem on @devs was last mounted, by the clock of the computer
/// that did it, which may be ahead of ours. Read from the devices: the open puts the time of
/// now in memory. None if a device was not there at that mount.
pub fn last_mount(devs: &[CString], opts: &OptsGiven) -> Option<u64> {
    of_one_mount(&mounts(devs, opts)?)
}

/// last_mount(), if that can be right by our clock too: for people to read.
pub fn last_mount_told(devs: &[CString], opts: &OptsGiven) -> Option<u64> {
    told(&mounts(devs, opts)?, now())
}

/// When each of @devs was last mounted.
fn mounts(devs: &[CString], opts: &OptsGiven) -> Option<Vec<u64>> {
    devs.iter()
        .map(|d| {
            let handle = read_super_silent(d, &mut opts.clone()).ok()?;
            let sb = handle.sb();
            Some(sb_member(sb, sb.dev_idx.into())?.last_mount.get())
        })
        .collect()
}

/// Whether the filesystem on @devs was formatted, but never mounted: it was not
/// shut down, but there is nothing on it to lose. The open makes it whole in memory.
pub fn never_used(devs: &[CString], opts: &OptsGiven) -> bool {
    devs.iter().all(|d| {
        read_super_silent(d, &mut opts.clone()).is_ok_and(|handle| !handle.sb().initialized())
    })
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The oldest of @times, which is true for each device, if they are of one mount
/// and of a clock that was set.
fn of_one_mount(times: &[u64]) -> Option<u64> {
    let (first, last) = (*times.iter().min()?, *times.iter().max()?);
    (first >= TOO_OLD && last - first <= ONE_MOUNT).then_some(first)
}

fn told(times: &[u64], now: u64) -> Option<u64> {
    of_one_mount(times).filter(|_| times.iter().all(|&t| t <= now))
}

/// @time as UTC, with its date if that is not @now's. Local time needs a call
/// that no safe code we have makes.
fn shown(time: u64, now: u64) -> String {
    let (day, minutes) = (time / DAY, time % DAY / 60);
    let clock = format!("{:02}:{:02} UTC", minutes / 60, minutes % 60);
    if day == now / DAY {
        return clock;
    }
    let (year, month, day) = date(day);
    format!("{clock} on {year}-{month:02}-{day:02}")
}

const DAY: u64 = 86400;

/// Year, month and day of the @days-th day after 1970-01-01, as `fs/`'s own
/// `DateTime` has them, which is private: years begin in March, so that a leap
/// day is a year's last, and 400 years have 146097 days.
fn date(days: u64) -> (u64, u64, u64) {
    let since = days + 719_468; // 0000-03-01
    let day = since % 146_097;
    let year = (day - day / 1460 + day / 36524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153; // March is 0
    let day = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    (since / 146_097 * 400 + year + next, month, day)
}

impl LastUse {
    /// What is said of a filesystem that was not shut down; no error, as it is no
    /// damage. Nothing is called fine unless all that was read is (@whole). How
    /// long before the end something had to be saved nobody can tell: a computer
    /// writes it much later (docs/gaps.md, G7).
    pub fn note(self, whole: bool) -> Option<String> {
        self.note_at(whole, now())
    }

    fn note_at(self, whole: bool, now: u64) -> Option<String> {
        let last = match self.left {
            Left::ShutDown => return None,
            Left::InUse => "may be lost",
            Left::CutOff => "were cut off and are lost",
        };
        let rest = match self.mounted {
            _ if !whole => String::new(),
            Some(time) if is_before(self.state, time) => format!(
                " What is read is its state of {}. What was saved later may be missing.",
                shown(self.state, now)
            ),
            Some(time) => format!(
                " Everything that was on it at {}, when it was last plugged in, and was not \
                 changed since is fine. Newer or changed files may be missing, empty or cut off.",
                shown(time, now)
            ),
            None => {
                format!(" The last changes {last}; what was saved before them is not affected.")
            }
        };
        Some(format!("note: This disk was not removed safely.{rest}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-25 14:05:09 UTC.
    const TIME: u64 = 1_798_207_509;

    #[test]
    fn a_time_is_used_only_if_it_can_be_right() {
        let now = TIME + 100;
        for (times, want) in [
            (vec![TIME], Some(TIME)),
            (vec![TIME, TIME - 60], Some(TIME - 60)),
            (vec![TIME - 61, TIME], None),
            (vec![TIME, 0], None),
            (vec![0], None),
            (vec![TOO_OLD - 1], None),
            (vec![TOO_OLD], Some(TOO_OLD)),
            (vec![now], Some(now)),
            (vec![], None),
        ] {
            assert_eq!(of_one_mount(&times), want, "{times:?}");
            assert_eq!(told(&times, now), want, "{times:?}");
        }
    }

    #[test]
    fn t3_a_mount_in_our_future_is_not_told_but_known() {
        for times in [vec![TIME + 1], vec![TIME, TIME + 1], vec![TIME + 7200]] {
            assert_eq!(of_one_mount(&times), Some(times[0]), "{times:?}");
            assert_eq!(told(&times, TIME), None, "{times:?}");
        }
    }

    #[test]
    fn the_date_is_shown_if_it_is_not_today() {
        assert_eq!(shown(TIME, TIME + 60), "14:05 UTC");
        assert_eq!(shown(TIME, TIME + 86400), "14:05 UTC on 2026-12-25");
        for (days, want) in [
            (0, (1970, 1, 1)),
            (16_436, (2015, 1, 1)),
            (18_320, (2020, 2, 28)),
            (18_321, (2020, 2, 29)),
            (18_322, (2020, 3, 1)),
            (20_818, (2026, 12, 31)),
            (20_819, (2027, 1, 1)),
            (47_541, (2100, 3, 1)),
        ] {
            assert_eq!(date(days), want, "{days}");
        }
    }

    #[test]
    fn a_disk_not_removed_safely_is_a_note() {
        const CUT: &str = "note: This disk was not removed safely. The last changes were cut off \
                           and are lost; what was saved before them is not affected.";
        const MAY: &str = "note: This disk was not removed safely. The last changes may be lost; \
                           what was saved before them is not affected.";
        const TIMED: &str = "note: This disk was not removed safely. Everything that was on it at \
                             14:05 UTC, when it was last plugged in, and was not changed since is \
                             fine. Newer or changed files may be missing, empty or cut off.";
        const OLDER: &str = "note: This disk was not removed safely. What is read is its state of 13:05 \
                             UTC. What was saved later may be missing.";
        const DAMAGED: &str = "note: This disk was not removed safely.";
        for (state, whole, want) in [
            (0, true, TIMED),
            (TIME, true, TIMED),
            (TIME - 3600, true, OLDER),
            (TIME - 3600, false, DAMAGED),
        ] {
            for left in [Left::InUse, Left::CutOff] {
                let last = LastUse {
                    left,
                    mounted: Some(TIME),
                    state,
                };
                assert_eq!(last.note_at(whole, TIME).as_deref(), Some(want), "{state}");
            }
        }
        for (left, mounted, whole, want) in [
            (Left::CutOff, None, true, Some(CUT)),
            (Left::InUse, None, true, Some(MAY)),
            (Left::CutOff, Some(TIME), true, Some(TIMED)),
            (Left::InUse, Some(TIME), true, Some(TIMED)),
            (Left::CutOff, None, false, Some(DAMAGED)),
            (Left::InUse, Some(TIME), false, Some(DAMAGED)),
            (Left::ShutDown, Some(TIME), true, None),
            (Left::ShutDown, None, false, None),
        ] {
            let said = LastUse {
                left,
                mounted,
                state: 0,
            }
            .note_at(whole, TIME);
            assert_eq!(said.as_deref(), want, "{left:?} {mounted:?} {whole}");
        }
    }
}
