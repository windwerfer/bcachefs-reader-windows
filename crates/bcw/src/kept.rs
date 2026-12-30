// SPDX-License-Identifier: GPL-2.0
//! What front.rs keeps of a drive for longer than one engine lives: what is refused since a
//! crash, and what the engines have noted.

use crate::asked::Ask;
use crate::damage::Damage;
use crate::messages::{Id, Note, What};
use crate::report::Report;
use bcw_core::names::{escape, printable, shorten};
use bcw_core::winname::folded;
use std::collections::HashSet;

/// Of how many things it is kept that they were said: a hostile image has any number.
const MAX_SAID: usize = 1 << 20;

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
