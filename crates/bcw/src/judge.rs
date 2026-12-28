// SPDX-License-Identifier: GPL-2.0
//! Which files of an image are good: `export` copies by it, and `check` counts.

use crate::doubt::{Doubt, Verdict};
use crate::lost::Lost;
use crate::report::Report;
use crate::walk::{Entry, Tree, below, kind, of, resolve, shown, walk};
use bcw_core::error::{Class, Error, Result};
use bcw_core::listing::Kind;
use bcw_core::names::escape;
use std::collections::HashSet;

/// What is below a directory.
pub struct Found {
    /// A directory comes before what is in it.
    pub entries: Vec<Entry>,
    /// The paths of the entries that could not be read.
    pub unread: Vec<Vec<u8>>,
}

/// All that is below the directory @path. What cannot be read is noted in
/// @report, which keeps what it names from here on.
pub fn find(img: &dyn Tree, path: &[Vec<u8>], report: &mut Report<'_>) -> Result<Found> {
    let top = resolve(img, path)?;
    if kind(&top.1).map_err(|e| of(path, e))? != Kind::Dir {
        return Err(Error::new(
            Class::Usage,
            format!("{}: not a directory", shown(path)),
        ));
    }
    let mut entries = Vec::new();
    report.keep();
    let unread = walk(img, path, top, true, report, &mut |e| {
        entries.push(e.clone());
        Ok(())
    })?;
    // the names of a directory are in order: such ones are next to each other
    entries.dedup_by(|e, before| {
        let twice = e.path == before.path;
        if twice {
            let name = escape(&e.path[e.path.len().min(parent(&e.path).len() + 1)..]);
            let why = format_args!("damaged: it has two entries called {name}; one is given");
            report.unread_folder(&below(path, parent(&e.path)), why);
        }
        twice
    });
    Ok(Found { entries, unread })
}

pub const DOUBTFUL_NAMES: &str =
    "what the image says of the names in it is damaged: some may be missing";

/// The directory that holds @path.
pub fn parent(path: &[u8]) -> &[u8] {
    let end = path.iter().rposition(|&b| b == b'/');
    &path[..end.unwrap_or(0)]
}

/// It is asked about the entries in the order they were found.
pub struct Judge<'a> {
    pub img: &'a dyn Tree,
    /// The directory that the paths of the entries start from.
    pub at: &'a [Vec<u8>],
    /// The directories whose names cannot be trusted, and all below them.
    doubted: HashSet<Vec<u8>>,
}

impl<'a> Judge<'a> {
    /// For what is below the directory @at. If the image cannot be trusted on
    /// where that is or what it holds, @report notes it.
    pub fn new(img: &'a dyn Tree, at: &'a [Vec<u8>], report: &mut Report<'_>) -> Self {
        let bad = |n: usize| resolve(img, &at[..n]).is_ok_and(|(dir, _)| img.doubtful_names(dir));
        let mut doubted = HashSet::new();
        if (0..=at.len()).any(bad) {
            report.unread_folder(&shown(at), DOUBTFUL_NAMES);
            doubted.insert(Vec::new());
        }
        Judge { img, at, doubted }
    }

    /// Whether the names in directory @e can be trusted, for what is below it: not if
    /// it may be none.
    pub fn names_of(&mut self, e: &Entry, report: &mut Report<'_>) {
        let above = self.doubted.contains(parent(&e.path));
        // a file's inode can say that it is a directory: an empty one then
        let file = || {
            let empty = self.img.readdir(e.inum, &e.inode).0.is_empty();
            empty && self.img.evidence((e.inum, &e.inode)).of_the_inode()
        };
        if let Some(why) = e.conflict() {
            report.unread_folder(&below(self.at, &e.path), format_args!("damaged: {why}"));
        } else if !above && (self.img.doubtful_names(e.inum) || file()) {
            report.unread_folder(&below(self.at, &e.path), DOUBTFUL_NAMES);
        } else if !above {
            return;
        }
        self.doubted.insert(e.path.clone());
    }

    /// Whether something is wrong with @e, a symlink or special file: it may be a
    /// file whose inode is damaged, but not if its directory says the same of it, or
    /// a symlink's target cannot be read. Noted in @report.
    pub fn not_whole(&self, e: &Entry, report: &mut Report<'_>) -> bool {
        let mut lost = self.lost();
        let sure = e.listed == Some(e.kind);
        let mut verdict = self.suspect(e, &mut lost).filter(|_| !sure);
        if verdict.is_none() {
            lost = Lost {
                why: self.targetless(e),
                ..self.lost()
            };
            verdict = lost.verdict();
        }
        if let Some(verdict) = verdict {
            report.bad_file(&below(self.at, &e.path), verdict, false, lost.skipped());
        }
        verdict.is_some()
    }

    /// Why the target of @e is not there, if it is a symlink. None has an empty one:
    /// that is what lost data reads as.
    fn targetless(&self, e: &Entry) -> Option<Error> {
        if e.kind != Kind::Symlink {
            return None;
        }
        match self.img.readlink(e.inum, &e.inode) {
            Ok(target) if target.is_empty() => {
                Some(Error::new(Class::Read, "a symlink without a target"))
            }
            Ok(_) => None,
            Err(why) => Some(why),
        }
    }

    /// For what there is against a file.
    pub fn lost(&self) -> Lost {
        Lost {
            disk_missing: self.img.disk_missing(),
            ..Lost::default()
        }
    }

    /// Whether something but its reads is against @e; what to @lost.
    pub fn suspect(&self, e: &Entry, lost: &mut Lost) -> Option<Verdict> {
        lost.evidence = self.img.evidence((e.inum, &e.inode));
        if let Some(why) = e.conflict() {
            lost.evidence.damage = Some(Doubt::and(lost.evidence.damage.take(), why));
        }
        if self.doubted.contains(parent(&e.path)) {
            lost.evidence.index.get_or_insert("names".into());
        }
        lost.verdict()
    }

    /// Why the file @e cannot be read whole, up to the first such place. Read only
    /// where it has data, as its size may be any; but its start always, as only a
    /// read shows that where its data is was lost.
    pub fn unreadable(&self, e: &Entry) -> Option<Error> {
        let (file, size, piece) = ((e.inum, &e.inode), e.inode.bi_size, self.img.piece());
        let mut next = (size != 0).then_some(0);
        while let Some(data) = next {
            let start = data - data % piece;
            let end = size.min(start.saturating_add(piece));
            if let Err(why) = self.img.read(file, start..end) {
                return Some(why);
            }
            next = self.img.data_from(file, end).filter(|&at| at < size);
        }
        None
    }

    /// Whether the file @e is not known to be good. Read only if nothing else says
    /// so.
    pub fn to_rescue(&self, e: &Entry) -> bool {
        let suspect = || self.suspect(e, &mut self.lost()).is_some();
        // again after the reads: they can meet more
        suspect() || self.unreadable(e).is_some() || suspect()
    }

    /// All that is against the file @e, with @why, what unreadable() says of it, as an
    /// export finds it: of a large file that cannot be read, that alone.
    pub fn judged(&self, e: &Entry, why: Option<Error>) -> Lost {
        let mut lost = Lost { why, ..self.lost() };
        if lost.why.is_none() || e.inode.bi_size <= self.img.piece() {
            self.suspect(e, &mut lost);
        }
        lost
    }
}
