// SPDX-License-Identifier: GPL-2.0
//! The directories of a drive that were read lately: Windows asks for the same names again
//! and again, and one directory can have any number of them.

use crate::walk::Entry;
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcw_core::winname::{Problem, folded, problem};
use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;

/// The most names that are kept, besides those that are in use.
const MAX_NAMES: usize = 200_000;

/// An inode of a subvolume: a SubvolInum that can be a key.
pub type Id = (u32, u64);

pub fn id(inum: SubvolInum) -> Id {
    (inum.subvol, inum.inum)
}

/// What a name leads to.
pub struct Node {
    /// Its path is from the root.
    pub entry: Entry,
    /// Whether it is damaged, though all of it may be read; looked for at the first read.
    pub bad: OnceCell<bool>,
}

/// Why a name of a directory leads to nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Not {
    /// It is of a kind that the drive does not show.
    Shown,
    /// It is damaged. The directory says whether it is one too.
    Readable { dir: bool },
}

pub struct Name {
    pub name: Vec<u8>,
    pub wide: Vec<u16>,
    /// What it leads to, once somebody asked.
    pub leads_to: OnceCell<Result<Rc<Node>, Not>>,
}

/// The names of a directory that Windows can hold.
pub struct Folder {
    /// In the order of their units.
    pub names: Vec<Name>,
    /// Where in `names` one is, by its folded().
    places: HashMap<String, usize>,
    /// There may be others, which could not be read.
    pub cut: bool,
}

impl Folder {
    /// Of @all its names, in byte order; those that Windows cannot hold go to @left_out. Of
    /// those that count as equal the first stays.
    pub fn new(all: Vec<Vec<u8>>, cut: bool, left_out: &mut dyn FnMut(&[u8], Problem)) -> Self {
        let mut names: Vec<Name> = Vec::with_capacity(all.len());
        let mut places = HashMap::with_capacity(all.len());
        for name in all {
            // one that Windows can hold is UTF-8
            let text = String::from_utf8_lossy(&name).into_owned();
            let equal = || {
                let first: usize = *places.get(&folded(&text))?;
                Some(Problem::CaseCollision(names[first].name.clone()))
            };
            if let Some(why) = problem(&name).or_else(equal) {
                left_out(&name, why);
                continue;
            }
            places.insert(folded(&text), names.len());
            names.push(Name {
                name,
                wide: text.encode_utf16().collect(),
                leads_to: OnceCell::new(),
            });
        }
        names.sort_by(|a, b| a.wide.cmp(&b.wide));
        for (nth, name) in names.iter().enumerate() {
            places.insert(folded(&String::from_utf8_lossy(&name.name)), nth);
        }
        Folder { names, places, cut }
    }

    /// Where the name is that Windows takes for @name.
    pub fn place(&self, name: &str) -> Option<usize> {
        self.places.get(&folded(name)).copied()
    }
}

struct Kept {
    folder: Rc<Folder>,
    /// By which question it was used last.
    used: u64,
}

/// Those that are kept. The root and what the present question has used stay; of the others
/// those go first that were not used for the longest time.
pub struct Folders {
    kept: HashMap<Id, Kept>,
    names: usize,
    /// How many names there may be before some go.
    room: usize,
    max: usize,
    question: u64,
}

impl Folders {
    pub fn new() -> Self {
        Folders::of(MAX_NAMES)
    }

    pub fn of(max: usize) -> Self {
        Folders {
            kept: HashMap::new(),
            names: 0,
            room: max,
            max,
            question: 0,
        }
    }

    pub fn next_question(&mut self) {
        self.question += 1;
    }

    pub fn get(&mut self, dir: Id) -> Option<Rc<Folder>> {
        let kept = self.kept.get_mut(&dir)?;
        kept.used = self.question;
        Some(kept.folder.clone())
    }

    pub fn add(&mut self, dir: Id, folder: Folder) -> Rc<Folder> {
        let (folder, used) = (Rc::new(folder), self.question);
        self.names += weight(&folder);
        let kept = Kept {
            folder: folder.clone(),
            used,
        };
        self.kept.insert(dir, kept);
        if self.names > self.room {
            self.make_room();
        }
        folder
    }

    /// Down to half of the most, and not again before as many have come: so looking through
    /// all of them costs little for each.
    fn make_room(&mut self) {
        let root = id(SubvolInum::ROOT);
        let may_go = |(dir, kept): (&Id, &Kept)| {
            (*dir != root && kept.used != self.question).then_some((kept.used, *dir))
        };
        let mut old: Vec<(u64, Id)> = self.kept.iter().filter_map(may_go).collect();
        old.sort_unstable();
        for (_, dir) in old {
            if self.names <= self.max / 2 {
                break;
            }
            if let Some(gone) = self.kept.remove(&dir) {
                self.names -= weight(&gone.folder);
            }
        }
        self.room = self.max.max(self.names + self.max / 2);
    }
}

/// An empty one takes room too.
fn weight(folder: &Folder) -> usize {
    folder.names.len() + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(names: usize) -> Folder {
        let all = (0..names).map(|n| format!("{n:06}").into_bytes()).collect();
        Folder::new(all, false, &mut |_, _| {})
    }

    fn there(f: &Folders) -> Vec<u64> {
        let mut all: Vec<u64> = f.kept.keys().map(|dir| dir.1).collect();
        all.sort_unstable();
        all
    }

    #[test]
    fn the_root_and_what_is_in_use_stay_and_the_oldest_go_first() {
        let root = id(SubvolInum::ROOT);
        let mut f = Folders::of(100);
        f.add(root, folder(9));
        for dir in 1..=4 {
            f.next_question();
            f.add((9, dir), folder(19));
        }
        // 90 names; 1 is used again, so that 2 is the oldest
        f.next_question();
        assert!(f.get((9, 1)).is_some());
        f.next_question();
        f.add((9, 5), folder(19));
        assert_eq!(there(&f), [1, 5, root.1]);
        // one that is larger than all may be, below another in the same question
        f.next_question();
        f.add((9, 6), folder(500));
        f.add((9, 7), folder(500));
        assert_eq!(there(&f), [6, 7, root.1]);
        // and small ones after it do not drive it out at once
        for dir in 10..14 {
            f.next_question();
            assert!(f.get((9, 7)).is_some());
            f.add((9, dir), folder(5));
        }
        assert_eq!(there(&f), [6, 7, 10, 11, 12, 13, root.1]);
        assert_eq!(f.names, f.kept.values().map(|k| weight(&k.folder)).sum());
    }
}
