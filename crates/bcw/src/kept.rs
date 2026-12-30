// SPDX-License-Identifier: GPL-2.0
//! What front.rs keeps of a drive for longer than one engine lives: what is refused since a
//! crash, what the engines have noted, and what they found last.

use crate::asked::Ask;
use crate::damage::Damage;
use crate::messages::{Id, Note, What};
use crate::report::Report;
use bcw_core::names::{escape, printable, shorten};
use bcw_core::winname::folded;
use std::collections::{HashMap, HashSet};
use winfsp::FileInfo;

/// Of how many things it is kept that they were said: a hostile image has any number.
const MAX_SAID: usize = 1 << 20;
/// Of how many paths it is kept what is there; the engine has as many files open.
const MAX_KNOWN: usize = 1000;

/// What was asked when an engine crashed.
#[derive(Default)]
pub struct Refused {
    /// Of these files no data is read.
    pub data: Vec<Vec<String>>,
    /// These, and all that is below, are not asked for.
    pub all: Vec<Vec<String>>,
    /// Both, for a message.
    pub shown: Vec<String>,
}

impl Refused {
    /// The paths of `all`, for an engine that does not know them.
    pub fn paths(&self) -> impl Iterator<Item = Vec<u16>> {
        let path = |names: &Vec<String>| format!("\\{}", names.join("\\"));
        self.all
            .iter()
            .map(move |n| path(n).encode_utf16().collect())
    }

    /// Whether @ask, which is about @path, is one of them.
    pub fn has(&self, ask: &Ask, path: &[u16]) -> bool {
        // mostly there are none
        if self.data.is_empty() && self.all.is_empty() {
            return false;
        }
        let path = names(path);
        self.all.iter().any(|dir| path.starts_with(dir))
            || (matches!(ask, Ask::Read(..)) && self.data.contains(&path))
    }
}

/// What was found at the last paths that were asked for. Nothing changes on the disk while
/// the drive is there, and Explorer asks more than 30 times for each file that it copies.
#[derive(Default)]
pub struct Known(HashMap<Vec<u16>, Found>);

#[derive(Clone, Copy)]
pub struct Found {
    pub info: FileInfo,
    /// Its number in the engine that was started as this one: another one does not know it.
    pub there: (u32, u64),
}

impl Known {
    pub fn get(&self, path: &[u16]) -> Option<Found> {
        self.0.get(path).copied()
    }

    /// Keeps that @path is @found, and gives those that make room for it.
    pub fn keep(&mut self, path: &[u16], found: Found) -> Vec<Found> {
        let mut gone = Vec::new();
        if self.0.len() >= MAX_KNOWN {
            gone.extend(self.0.drain().map(|(_, found)| found));
        }
        gone.extend(self.0.insert(path.to_vec(), found));
        gone
    }
}

/// The names of @path, to compare it as the drive does.
pub fn names(path: &[u16]) -> Vec<String> {
    let path = String::from_utf16_lossy(path);
    let names = path.split('\\').filter(|name| !name.is_empty());
    names.map(folded).collect()
}

/// @path for a message, as all others show one.
pub fn shown(path: &[u16]) -> String {
    let path = String::from_utf16_lossy(path);
    let names: Vec<_> = path.split('\\').filter(|name| !name.is_empty()).collect();
    shorten(format!("/{}", escape(names.join("/").as_bytes())))
}

/// What the engines have noted.
#[derive(Default)]
pub struct Noted {
    said: HashSet<(What, Id, Option<Vec<u8>>)>,
    pub left_out: u64,
    pub damage: Option<Damage>,
}

impl Noted {
    /// Has @report say it, if none has before.
    pub fn note(&mut self, note: Note, report: &mut Report<'_>) {
        let Noted { said, left_out, .. } = self;
        let of = (note.what, note.of.0, note.of.1);
        if said.contains(&of) {
            return;
        }
        if said.len() < MAX_SAID {
            said.insert(of);
        }
        let path = printable(note.path.as_bytes());
        let why = printable(note.why.as_bytes());
        match note.what {
            What::Unread => report.unread(&path, why),
            What::UnreadFolder => report.unread_folder(&path, why),
            What::LeftOut => {
                *left_out += 1;
                report.unsupported(&path, why);
            }
        }
    }

    /// @damage is known too.
    pub fn damage(&mut self, damage: Damage) {
        let known = self.damage.take();
        self.damage = Some(match known {
            Some(known) => known.and(damage),
            None => damage,
        });
    }
}
