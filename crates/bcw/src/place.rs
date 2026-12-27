// SPDX-License-Identifier: GPL-2.0
//! Where the folders of an image lead to a subvolume, by going up from it one folder at
//! a time. Upstream's `namei::inum_to_path()` does that in one transaction, which a deep
//! tree is too much for.

use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcw_core::listing::{Place, SubvolState};
use bcw_core::winname::{MAX_PATH_BYTES, holds_path};
use std::collections::{HashMap, HashSet};

/// What there is above a folder.
pub enum Above {
    /// Nothing: it is the root of all.
    Top,
    /// This folder, and the name it has there.
    Folder(SubvolInum, Vec<u8>),
    /// None that leads to it.
    Nothing,
    /// Nobody can tell.
    Unread,
}

/// The most bytes of paths, and of what else is known of folders, that are kept to find
/// others by.
const MAX_KNOWN: usize = 64 << 20;

/// About what is kept of a folder besides its path.
const OF_A_FOLDER: usize = 64;

/// The folders of one image that are looked at in all: a hostile one can have many
/// subvolumes that are each very deep. Past it no place can be told.
const MOST_STEPS: usize = 1 << 22;

/// The places of folders, found with @above.
pub struct Places<F: FnMut(SubvolInum) -> Above> {
    above: F,
    /// Those found, and their folders': snapshots are often side by side or in one another.
    /// And every folder on a way that led nowhere.
    known: HashMap<(u32, u64), Place>,
    room: usize,
    steps: usize,
}

impl<F: FnMut(SubvolInum) -> Above> Places<F> {
    pub fn new(above: F) -> Self {
        Places {
            above,
            known: HashMap::new(),
            room: MAX_KNOWN,
            steps: MOST_STEPS,
        }
    }

    /// Where the subvolume with the root @folder is; one that holds no files has no place.
    pub fn of_subvolume(&mut self, folder: SubvolInum, state: SubvolState) -> Place {
        match state.holds_files() {
            true => self.of(folder),
            false => Place::Nowhere,
        }
    }

    pub fn of(&mut self, folder: SubvolInum) -> Place {
        let mut way = HashSet::from([key(folder)]);
        let (mut at, mut names, mut len) = (folder, Vec::new(), 0);
        let mut first = None;
        let top = loop {
            if let Some(place) = self.known.get(&key(at)) {
                break place.clone();
            }
            let Some(steps) = self.steps.checked_sub(1) else {
                break Place::Unread;
            };
            self.steps = steps;
            match (self.above)(at) {
                Above::Top => break Place::At(b"/".to_vec()),
                Above::Nothing => break Place::Nowhere,
                Above::Unread => break Place::Unread,
                Above::Folder(dir, name) => {
                    len += 1 + name.len();
                    if len > MAX_PATH_BYTES {
                        // those above it may not be too deep
                        return self.know(folder, Place::TooLong);
                    }
                    if !way.insert(key(dir)) {
                        break Place::Nowhere;
                    }
                    first = first.or(Some(dir));
                    names.push(name);
                    at = dir;
                }
            }
        };
        let Place::At(path) = top else {
            for (subvol, inum) in way {
                self.know(SubvolInum { subvol, inum }, top.clone());
            }
            return top;
        };
        let mut path = if path == b"/" { Vec::new() } else { path };
        let last = names.first().cloned();
        for name in names.iter().skip(1).rev() {
            down(&mut path, name);
        }
        if let Some(dir) = first {
            self.know(dir, Place::At(or_root(path.clone())));
        }
        if let Some(name) = last {
            down(&mut path, &name);
        }
        if !holds_path(path.get(1..).unwrap_or_default()) {
            return self.know(folder, Place::TooLong);
        }
        self.know(folder, Place::At(or_root(path)))
    }

    /// @place, which is kept as that of @folder if there is room.
    fn know(&mut self, folder: SubvolInum, place: Place) -> Place {
        let path = match &place {
            Place::At(path) => path.len(),
            _ => 0,
        };
        if let Some(room) = self.room.checked_sub(path + OF_A_FOLDER) {
            self.room = room;
            self.known.insert(key(folder), place.clone());
        }
        place
    }
}

fn key(folder: SubvolInum) -> (u32, u64) {
    (folder.subvol, folder.inum)
}

fn down(path: &mut Vec<u8>, name: &[u8]) {
    path.push(b'/');
    path.extend_from_slice(name);
}

fn or_root(path: Vec<u8>) -> Vec<u8> {
    if path.is_empty() { b"/".to_vec() } else { path }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(inum: u64) -> SubvolInum {
        SubvolInum { subvol: 1, inum }
    }

    /// Of a tree where folder @n is in folder @n - 1 as @name, and 0 is the root; with
    /// how many steps that took.
    fn places(name: &str, of: &[u64]) -> (Vec<Place>, u64) {
        let mut steps = 0;
        let mut places = Places::new(|at: SubvolInum| {
            steps += 1;
            match at.inum {
                0 => Above::Top,
                n => Above::Folder(folder(n - 1), name.into()),
            }
        });
        let found = of.iter().map(|&n| places.of(folder(n))).collect();
        drop(places);
        (found, steps)
    }

    fn at(path: String) -> Place {
        Place::At(path.into())
    }

    #[test]
    fn a_path_is_told_from_the_root_down() {
        assert_eq!(
            places("d", &[0, 1, 3]).0,
            [at("/".into()), at("/d".into()), at("/d/d/d".into())]
        );
        let mut found = Places::new(|at: SubvolInum| match at.inum {
            0 => Above::Top,
            1 => Above::Folder(folder(0), b"snaps".to_vec()),
            n => Above::Folder(folder(1), format!("s{n}").into_bytes()),
        });
        for (n, path) in [(2, "/snaps/s2"), (1, "/snaps"), (3, "/snaps/s3")] {
            assert_eq!(found.of(folder(n)), at(path.into()));
        }
    }

    #[test]
    fn a_deep_tree_has_its_path_and_one_too_deep_for_windows_none() {
        let deepest = 32_768 / 2;
        assert_eq!(places("d", &[3000]).0, [at("/d".repeat(3000))]);
        assert_eq!(places("d", &[deepest]).0, [at("/d".repeat(16_384))]);
        assert_eq!(places("d", &[deepest + 1]).0, [Place::TooLong]);
        // as many letters, but more bytes
        assert_eq!(places("\u{20ac}", &[deepest]).0.len(), 1);
        assert_eq!(
            places("\u{20ac}", &[deepest]).0,
            [at("/\u{20ac}".repeat(16_384))]
        );
        let (found, steps) = places("d", &[u64::MAX]);
        assert_eq!((found, steps), (vec![Place::TooLong], 49_151));
    }

    #[test]
    fn what_is_found_is_not_looked_for_again() {
        let all: Vec<_> = (0..=400).collect();
        assert_eq!(places("d", &all).1, 401);
        assert_eq!(places("d", &[300; 300]).1, 301);
    }

    /// Of a tree where folder @n is in folder @n - 1 down from 0, of which @end is said: the
    /// places of 4000 more in folder 3000, and how many steps they took.
    fn side_by_side(end: fn() -> Above) -> (Vec<Place>, usize) {
        let mut steps = 0;
        let mut places = Places::new(|at: SubvolInum| {
            steps += 1;
            match at.inum {
                0 => end(),
                n => Above::Folder(folder((n - 1).min(3000)), b"d".to_vec()),
            }
        });
        let mut found: Vec<_> = (0..4000).map(|n| places.of(folder(3001 + n))).collect();
        drop(places);
        found.dedup();
        (found, steps)
    }

    #[test]
    fn t4_a_way_that_led_nowhere_is_not_gone_again() {
        assert_eq!(side_by_side(|| Above::Unread), (vec![Place::Unread], 7001));
        assert_eq!(
            side_by_side(|| Above::Nothing),
            (vec![Place::Nowhere], 7001)
        );
    }

    #[test]
    fn t4_the_steps_of_an_image_have_an_end() {
        let mut steps = 0;
        let mut places = Places::new(|at: SubvolInum| {
            steps += 1;
            match at.inum {
                0 => Above::Top,
                // each has a way of its own, too long for Windows
                n => Above::Folder(folder(n - 1), b"d".to_vec()),
            }
        });
        let mut of = |n| places.of(folder(n));
        assert_eq!(of(1), at("/d".into()));
        for n in 1..100 {
            let place = of(n * 1_000_000);
            assert!(matches!(place, Place::TooLong | Place::Unread), "{n}");
        }
        assert_eq!(of(99_000_000), Place::Unread);
        assert_eq!(of(1), at("/d".into()), "it is known");
        drop(places);
        assert_eq!(steps, MOST_STEPS);
    }

    #[test]
    fn below_what_cannot_be_read_nobody_can_tell() {
        let mut found = Places::new(|at: SubvolInum| match at.inum {
            1 => Above::Unread,
            n => Above::Folder(folder(n - 1), b"a".to_vec()),
        });
        for n in 1..=3 {
            assert_eq!(found.of(folder(n)), Place::Unread, "{n}");
        }
    }

    #[test]
    fn t5_a_deleted_subvolume_is_nowhere_and_not_looked_for() {
        let mut steps = 0;
        let mut found = Places::new(|_| {
            steps += 1;
            Above::Unread
        });
        for (state, place) in [
            (SubvolState::Deleted, Place::Nowhere),
            (SubvolState::Unlinked, Place::Nowhere),
            (SubvolState::Live, Place::Unread),
            (SubvolState::Unknown(7), Place::Unread),
        ] {
            assert_eq!(found.of_subvolume(folder(1), state), place, "{state:?}");
        }
        drop(found);
        assert_eq!(steps, 1);
    }

    #[test]
    fn a_loop_and_a_folder_that_nothing_leads_to_are_nowhere() {
        let mut found = Places::new(|at: SubvolInum| match at.inum {
            1 => Above::Nothing,
            2 => Above::Folder(folder(1), b"a".to_vec()),
            3 => Above::Folder(folder(4), b"b".to_vec()),
            4 => Above::Folder(folder(3), b"c".to_vec()),
            n => Above::Folder(folder(n), b"self".to_vec()),
        });
        for n in 1..=5 {
            assert_eq!(found.of(folder(n)), Place::Nowhere, "{n}");
        }
    }
}
