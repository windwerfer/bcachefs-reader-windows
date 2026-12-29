// SPDX-License-Identifier: GPL-2.0
//! When the last use of a filesystem began, and what is said of one whose end was cut off.

use bcachefs_kernel::opts::OptsGiven;
use bcachefs_kernel::sb::io::read_super_silent;
use bcachefs_kernel::sb::members::sb_member;
use std::ffi::CString;

/// What is said if the newest flush of a disk's last use is not whole: the state before it is
/// what is read. Not said of every disk that was not shut down, as mostly nothing is lost.
pub const CUT_OFF: &str = "note: This disk was not removed safely. The last changes were cut off \
                           and are lost.";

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

/// The oldest of @times, which is true for each device, if they are of one mount
/// and of a clock that was set.
fn of_one_mount(times: &[u64]) -> Option<u64> {
    let (first, last) = (*times.iter().min()?, *times.iter().max()?);
    (first >= TOO_OLD && last - first <= ONE_MOUNT).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-25 14:05:09 UTC.
    const TIME: u64 = 1_798_207_509;

    #[test]
    fn a_time_is_used_only_if_it_can_be_right() {
        for (times, want) in [
            (vec![TIME], Some(TIME)),
            (vec![TIME, TIME - 60], Some(TIME - 60)),
            (vec![TIME - 61, TIME], None),
            (vec![TIME, 0], None),
            (vec![0], None),
            (vec![TOO_OLD - 1], None),
            (vec![TOO_OLD], Some(TOO_OLD)),
            (vec![], None),
        ] {
            assert_eq!(of_one_mount(&times), want, "{times:?}");
        }
    }
}
