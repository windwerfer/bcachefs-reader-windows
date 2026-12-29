// SPDX-License-Identifier: GPL-2.0
//! `export`: the tree below a directory of the image, written to the host.

use crate::doubt::Verdict;
use crate::ending::Good;
use crate::judge::{Found, Judge, find, parent};
use crate::lost::{Lost, part_name};
use crate::out::{
    Create, FAT32_MAX, Nowhere, Out, free, gone, has_no_room, host_time, is_full, is_too_large,
    named, real_name, removed, written,
};
use crate::renamed::{MAX_FREE_NAMES, Names, Renamed, check, write_list};
use crate::report::Report;
use crate::rescue::salvage;
use crate::walk::{Entry, Tree, below, host_shown};
use crate::{host, joined};
use bcw_core::error::Result;
use bcw_core::listing::Kind;
use bcw_core::winname::{HOST_WIDTH, folded, numbered};
use std::collections::HashSet;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// @to, where Names has it, below @root.
fn host_path(root: &Path, to: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    p.extend(to.split('/'));
    p
}

/// How to export.
#[derive(Clone, Copy)]
pub struct How {
    /// Save what can be read of the damaged files, and leave out the others, which an
    /// export before gave.
    pub rescue: bool,
    /// Those too.
    pub all: bool,
    /// Change no name: one that Windows cannot hold is an error.
    pub strict: bool,
}

impl How {
    /// Whether the files that are not damaged are wanted.
    fn good(&self) -> bool {
        !self.rescue || self.all
    }
}

/// The tree below @path, into @dir. A name that Windows cannot hold is changed, and all
/// that were go to a list at the end; or if that is not wanted, one stops the export before
/// anything is written.
/// Symlinks and special files are not written yet (phase 2), and each one is
/// said. What cannot be read is noted in @report, and the rest is exported; at
/// the end all that is not there, or not whole, goes to a list.
/// A damaged file is not exported, or to be rescued under the name of a part. One that
/// only cannot be checked is, and the list names it.
/// Nothing is said about sizes before: what does not fit is named, and it goes on, as `cp`
/// does. Holes are not read, so the time grows with the data and not with what an inode claims.
pub fn export(
    img: &dyn Tree,
    create: &Create<'_>,
    path: &[Vec<u8>],
    dir: &Path,
    how: How,
    report: &mut Report<'_>,
) -> Result<()> {
    let Found {
        entries: plan,
        unread,
    } = find(img, path, report)?;
    let paths = || plan.iter().map(|e| e.path.as_slice());
    if how.strict {
        check(paths())?;
    }
    let names = Names::new(paths().chain(unread.iter().map(Vec::as_slice)), how.strict);
    std::fs::create_dir_all(dir).map_err(|e| host(host_shown(dir), &e))?;
    let judge = Judge::new(img, path, report);
    let mut export = Export {
        judge,
        create,
        dir,
        how,
        names,
        renamed: Renamed::default(),
        folders: HashSet::new(),
        unmade: HashSet::new(),
        files: Good::default(),
    };
    let mut stopped = None;
    let done = plan.iter().try_for_each(|e| {
        let done = export.entry(e, report);
        if done.is_err() {
            stopped = Some(below(path, &e.path));
        }
        done
    });
    let Export { names, renamed, .. } = &export;
    report.ended(export.files, how.rescue, stopped, img.details(), |text| {
        write_list((create, dir), names, "bcw-skipped", |out| {
            out.write(text.as_bytes())
        })
    });
    if renamed.count() != 0 {
        let list = write_list((create, dir), names, "bcw-renamed", |out| {
            renamed.write(names, out)
        });
        report.renamed(renamed.count(), list);
    }
    done
}

/// Why the host did not take a file of @size bytes, or a folder, at @to.
fn refused(to: &Path, why: &io::Error, size: u64) -> String {
    if is_too_large(why, size) {
        return format!("the file claims {size} bytes, more than the target can hold");
    }
    let said = host(host_shown(to), why).msg;
    match (is_full(why), size > FAT32_MAX) {
        (false, _) => said,
        (true, false) => said + "; the target is full",
        (true, true) => {
            said + "; the target is full or cannot hold a file this large (FAT32: 4 GiB at most)"
        }
    }
}

/// Whether every other file would meet @e too, or, for a file that is there
/// already, @dir is not the place for this export.
fn ends_the_export(e: &io::Error) -> bool {
    use io::ErrorKind::{AlreadyExists, ReadOnlyFilesystem};
    matches!(e.kind(), AlreadyExists | ReadOnlyFilesystem)
}

/// Whether what is at @to is called so, but for the case of letters, and was not found by
/// a short name.
fn has_its_name(to: &Path) -> bool {
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    real_name(to).is_none_or(|real| folded(&real) == folded(&name))
}

/// A name for a part of a file, and as it is told.
struct Place {
    path: PathBuf,
    told: String,
}

/// Why a file was not exported whole.
enum Failed {
    /// It is damaged: where what could be read is kept, if it is, and why.
    Bad(Verdict, Option<PathBuf>, String),
    /// The host does not take it.
    Host(io::Error),
    /// It is not damaged, and only damaged files are wanted.
    LeftOut,
    /// It is whole, but under the name of a part, this one; and why nobody can tell
    /// whether it is right, if that is so.
    Unnamed(io::Error, PathBuf, Option<String>),
}

struct Export<'a> {
    judge: Judge<'a>,
    create: &'a Create<'a>,
    dir: &'a Path,
    how: How,
    names: Names,
    renamed: Renamed<'a>,
    /// The directories that a rescue has found or made.
    folders: HashSet<&'a [u8]>,
    /// Those that the target did not take: nothing in them can be written.
    unmade: HashSet<&'a [u8]>,
    files: Good,
}

impl<'a> Export<'a> {
    /// @e exported, skipped, or noted in @report; an error ends the export.
    fn entry(&mut self, e: &'a Entry, report: &mut Report<'_>) -> Result<()> {
        let to = host_path(self.dir, &self.names.of(&e.path));
        if e.kind == Kind::Dir {
            self.judge.names_of(e, report);
        }
        if matches!(e.kind, Kind::Dir | Kind::File) && self.unmade.contains(parent(&e.path)) {
            if e.kind == Kind::Dir {
                self.unmade.insert(&e.path);
            }
            let path = below(self.judge.at, &e.path);
            report.not_copied(&path, "its folder could not be made", false);
            return Ok(());
        }
        let written = match e.kind {
            Kind::Dir => {
                // else only what a file needs is made
                match self.how.good() {
                    true => self.make_dir(&e.path, &to),
                    false => Ok(()),
                }
            }
            Kind::File => match self.file(e, &to, report) {
                Ok(unchecked) => {
                    self.renamed.made(&mut self.names, &e.path, None);
                    self.files.copied += 1;
                    if let Some(why) = unchecked {
                        report.unchecked(&below(self.judge.at, &e.path), why);
                    }
                    Ok(())
                }
                Err(Failed::LeftOut) => {
                    self.files.left_out += 1;
                    Ok(())
                }
                Err(Failed::Host(e)) => Err(e),
                Err(Failed::Bad(verdict, kept, why)) => {
                    if kept.is_some() {
                        self.renamed.made(&mut self.names, &e.path, kept.as_deref());
                    }
                    let path = below(self.judge.at, &e.path);
                    report.bad_file(&path, verdict, kept.is_some(), why);
                    Ok(())
                }
                Err(Failed::Unnamed(why, part, unchecked)) => {
                    self.renamed.made(&mut self.names, &e.path, Some(&part));
                    let path = below(self.judge.at, &e.path);
                    if let Some(why) = unchecked {
                        report.unchecked(&path, why);
                    }
                    report.unwritten(
                        &path,
                        format_args!(
                            "all of it is in {}, which could not be renamed: {why}",
                            host_shown(&part)
                        ),
                    );
                    Ok(())
                }
            },
            k => {
                if self.judge.not_whole(e, report) || !self.how.good() {
                    return Ok(());
                }
                report.unsupported(
                    &below(self.judge.at, &e.path),
                    match k {
                        Kind::Symlink => "a symlink",
                        _ => "a special file",
                    },
                );
                Ok(())
            }
        };
        let size = match e.kind {
            Kind::File => e.inode.bi_size,
            _ => 0,
        };
        match written {
            Err(why) if ends_the_export(&why) => {
                let mut e = host(host_shown(&to), &why);
                if why.kind() == io::ErrorKind::AlreadyExists {
                    e.msg += "; nothing is overwritten, so export into an empty folder";
                }
                Err(e)
            }
            Err(why) => {
                if e.kind == Kind::Dir {
                    self.unmade.insert(&e.path);
                }
                let said = refused(&to, &why, size);
                report.not_copied(&below(self.judge.at, &e.path), said, has_no_room(&why));
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }

    /// The file @e at @to. It has a name that says it is a part until it is whole;
    /// it keeps that if bcw is killed, or if something is missing and what there is
    /// was asked for. Otherwise nothing is left of it. A small one is read before it
    /// is made. Why nobody can tell whether it is right, if that is so.
    fn file(
        &mut self,
        e: &'a Entry,
        to: &Path,
        report: &mut Report<'_>,
    ) -> std::result::Result<Option<String>, Failed> {
        let file = (e.inum, &e.inode);
        let mut to = to.to_path_buf();
        if e.inode.bi_size <= self.judge.img.piece() {
            let mut data = Vec::new();
            let read = self.judge.img.read_file(file, &mut |d| {
                data.extend_from_slice(d);
                Ok(())
            });
            let mut lost = Lost {
                why: read.err(),
                ..self.judge.lost()
            };
            self.judge.suspect(e, &mut lost);
            match lost.is_bad() {
                false if !self.how.good() => return Err(Failed::LeftOut),
                false => return self.good(e, &to, &data, lost.unchecked(), report),
                true if !self.how.rescue => return Err(bad(&lost, |why| why)),
                true => {}
            }
        }
        if !self.how.good() {
            if !self.judge.to_rescue(e) {
                return Err(Failed::LeftOut);
            }
            self.folders_of(e).map_err(Failed::Host)?;
            // one of them can have got another name
            to = host_path(self.dir, &self.names.of(&e.path));
        }
        // before all of it is read for nothing; but the good file of an export before does
        // no harm: @to is not made
        if self.how.good() {
            self.unless_taken(&e.path, None, &mut to, free)
                .map_err(Failed::Host)?;
        }
        match self.part_file(e, &to).map_err(Failed::Host)? {
            Some((at, out)) => self.in_pieces(e, &to, (at, out), report),
            None => self.at_once(e, &to, report),
        }
    }

    /// @step for @to, where @path of the image goes. If this export made what is there
    /// already, @path gets another name, @to is that, and @step is done again. So it is on
    /// Windows, which finds a file by more names than its own. @part: the file, if it is
    /// there under another name.
    fn unless_taken<T>(
        &mut self,
        path: &[u8],
        part: Option<&Path>,
        to: &mut PathBuf,
        step: impl Fn(&Path) -> io::Result<T>,
    ) -> io::Result<T> {
        match step(to) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                *to = self.another(path, part, to).ok_or(e)?;
                step(to)
            }
            r => r,
        }
    }

    /// A free place for @path of the image, if what is at @to is this export's own, or is
    /// @part. None with --strict-names.
    fn another(&mut self, path: &[u8], part: Option<&Path>, to: &Path) -> Option<PathBuf> {
        let there = real_name(to).filter(|_| !self.how.strict)?;
        let planned = self.names.planned(path).into_owned();
        let (above, name) = planned.rsplit_once('/').unwrap_or(("", &planned));
        let is_part = part.and_then(Path::file_name) == Some(there.as_ref());
        // a rescue makes only folders here, and may meet those of the export before it
        let rescued = !self.how.good() && !has_its_name(to);
        if !is_part && !rescued && !self.names.is_made(&joined(above, &there)) {
            return None;
        }
        for n in 2.. {
            let new = numbered(name, n, HOST_WIDTH);
            let at = to.with_file_name(&new);
            if self.names.is_taken(&joined(above, &new)) {
                continue;
            }
            match free(&at) {
                r if r.is_ok() || (rescued && at.is_dir()) => {
                    self.names.move_to(path, &new);
                    return Some(at);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                _ => return None,
            }
        }
        None
    }

    /// Directory @path of the image at @to; a rescue takes one that is there.
    fn make_dir(&mut self, path: &'a [u8], to: &Path) -> io::Result<()> {
        let mut to = to.to_path_buf();
        let rescue = !self.how.good();
        self.unless_taken(path, None, &mut to, |to| match std::fs::create_dir(to) {
            Err(_) if rescue && to.is_dir() && has_its_name(to) => Ok(()),
            r => r,
        })?;
        self.renamed.made(&mut self.names, path, None);
        Ok(())
    }

    /// The directories that the file @e is in, as far as they are not there. From the top:
    /// below one that is another's, by its short name, all would be another's.
    fn folders_of(&mut self, e: &'a Entry) -> io::Result<()> {
        let above = |dir: &&'a [u8]| (!dir.is_empty()).then(|| parent(dir));
        let mut unknown: Vec<_> = std::iter::successors(Some(parent(&e.path)), above)
            .take_while(|dir| !dir.is_empty() && !self.folders.contains(dir))
            .collect();
        while let Some(dir) = unknown.pop() {
            let to = host_path(self.dir, &self.names.of(dir));
            if !to.is_dir() || !has_its_name(&to) {
                self.make_dir(dir, &to)?;
            }
            self.folders.insert(dir);
        }
        Ok(())
    }

    /// The file @e at @to, all of whose @data is good. Where no name of a part can
    /// be made it gets its own at once.
    fn good(
        &mut self,
        e: &Entry,
        to: &Path,
        data: &[u8],
        unchecked: Option<String>,
        report: &mut Report<'_>,
    ) -> std::result::Result<Option<String>, Failed> {
        let mut to = to.to_path_buf();
        let (at, out) = match self.part_file(e, &to).map_err(Failed::Host)? {
            Some((place, out)) => (place.path, out),
            None => {
                let create = self.create;
                let out = self.unless_taken(&e.path, None, &mut to, create);
                (to.clone(), out.map_err(Failed::Host)?)
            }
        };
        let f = written(out, |out| out.write(data));
        let f = f.map_err(|e| Failed::Host(removed(&at, e)))?;
        self.set_time(e, &f, &to, report);
        drop(f);
        if at == to {
            return Ok(unchecked);
        }
        match self.unless_taken(&e.path, Some(&at), &mut to, |to| named(&at, to)) {
            Ok(()) => Ok(unchecked),
            Err(why) if why.kind() == io::ErrorKind::AlreadyExists => {
                Err(Failed::Host(removed(&at, why)))
            }
            Err(why) => Err(Failed::Unnamed(why, at, unchecked)),
        }
    }

    /// The file @e to @out, the new file at @at, which gets the name @to if
    /// nothing is missing.
    fn in_pieces(
        &mut self,
        e: &Entry,
        to: &Path,
        (place, out): (Place, Box<dyn Out>),
        report: &mut Report<'_>,
    ) -> std::result::Result<Option<String>, Failed> {
        let (size, at) = (e.inode.bi_size, &place.path);
        let mut lost = self.judge.lost();
        let worthless = |lost: &Lost| match self.how.rescue {
            true => lost.why.is_some() && lost.unread == size,
            false => lost.is_bad(),
        };
        let f = written(out, |out| {
            self.copy(e, self.how.rescue, &mut lost, out)?;
            // finish() sets the length, which can fill a disk without sparse files
            match worthless(&lost) {
                true => Err(io::ErrorKind::InvalidData.into()),
                false => Ok(()),
            }
        });
        let f = match f {
            Ok(f) => f,
            Err(_) if worthless(&lost) => return Err(bad(&lost, |why| gone(at, why))),
            Err(why) if has_no_room(&why) && self.may_be_smaller(e, &mut lost) => {
                let why = match is_too_large(&why, size) {
                    true => String::new(),
                    false => format!(" ({why})"),
                };
                let no_room = |lost: String| {
                    format!(
                        "{lost}; its size of {size} bytes may be wrong too, and has no room in \
                         the target{why}"
                    )
                };
                return Err(bad(&lost, |why| gone(at, no_room(why))));
            }
            Err(why) => return Err(Failed::Host(removed(at, why))),
        };
        if let Some(verdict) = lost.verdict().filter(|_| lost.is_bad()) {
            self.set_time(e, &f, at, report);
            drop(f);
            let why = lost.kept(size, &place.told);
            return Err(Failed::Bad(verdict, Some(place.path), why));
        }
        self.set_time(e, &f, to, report);
        drop(f);
        self.unless_taken(&e.path, Some(at), &mut to.to_path_buf(), |to| named(at, to))
            .map_err(|why| Failed::Unnamed(why, at.clone(), lost.unchecked()))?;
        Ok(lost.unchecked())
    }

    /// Whether the size of @e may be wrong, with what is against it added to @lost.
    fn may_be_smaller(&self, e: &Entry, lost: &mut Lost) -> bool {
        if !lost.is_bad() {
            self.judge.suspect(e, lost);
        }
        lost.is_bad() || lost.evidence.of_the_size()
    }

    /// The file @e at @to, as it can have no other name. It is read once before
    /// it is made: a damaged one is not kept.
    fn at_once(
        &mut self,
        e: &Entry,
        to: &Path,
        report: &mut Report<'_>,
    ) -> std::result::Result<Option<String>, Failed> {
        let whole = |out: &mut dyn Out| {
            let mut lost = self.judge.lost();
            self.copy(e, false, &mut lost, out).map(|()| lost)
        };
        let not_kept = |why: String| match self.how.rescue {
            true => {
                format!("{why}; what could be read was not kept, as no NAME.incomplete can be made")
            }
            false => why,
        };
        let lost = whole(&mut Nowhere).map_err(Failed::Host)?;
        if lost.is_bad() {
            return Err(bad(&lost, not_kept));
        }
        let out = (self.create)(to).map_err(Failed::Host)?;
        let mut lost = self.judge.lost();
        let f = written(out, |out| {
            lost = whole(out)?;
            match lost.is_bad() {
                true => Err(io::ErrorKind::InvalidData.into()),
                false => Ok(()),
            }
        });
        match f {
            Ok(f) => {
                self.set_time(e, &f, to, report);
                Ok(lost.unchecked())
            }
            Err(_) if lost.is_bad() => Err(bad(&lost, |why| gone(to, not_kept(why)))),
            Err(why) => Err(Failed::Host(removed(to, why))),
        }
    }

    /// @e to @out, up to the first place that cannot be read, or with @rescue
    /// all that can be; what is wrong with it to @lost. The holes are skipped.
    fn copy(&self, e: &Entry, rescue: bool, lost: &mut Lost, out: &mut dyn Out) -> io::Result<()> {
        let (img, file, size) = (self.judge.img, (e.inum, &e.inode), e.inode.bi_size);
        let mut at = 0;
        while at < size {
            let end = size.min(at.saturating_add(img.piece()));
            match img.read(file, at..end) {
                Ok(data) => out.write(&data)?,
                Err(why) if rescue => {
                    lost.why.get_or_insert(why);
                    // whole pieces of which nothing can be read
                    let blind = img.blind_to(file, at).map_or(at, |to| self.piece_of(e, to));
                    if blind > end {
                        lost.unread += blind - at;
                        out.skip(blind - at);
                        at = blind;
                        continue;
                    }
                    lost.unread += salvage(img, file, at..end, out)?;
                }
                Err(why) => {
                    lost.why = Some(why);
                    return Ok(());
                }
            }
            at = end;
            if at < size {
                let data = img.data_from(file, at).unwrap_or(size);
                let next = self.piece_of(e, data).max(at);
                if next > at {
                    out.skip(next - at);
                }
                at = next;
            }
        }
        self.judge.suspect(e, lost);
        Ok(())
    }

    /// Where the piece of the file @e begins that holds the byte @at; its end if that is past it.
    fn piece_of(&self, e: &Entry, at: u64) -> u64 {
        match at < e.inode.bi_size {
            true => at - at % self.judge.img.piece(),
            false => e.inode.bi_size,
        }
    }

    /// A file whose time cannot be set is whole all the same: it is said.
    fn set_time(&self, e: &Entry, f: &File, to: &Path, report: &mut Report<'_>) {
        let (sec, nsec) = self.judge.img.time(e.inode.bi_mtime);
        match host_time(sec, nsec) {
            Some(t) => {
                if let Err(why) = f.set_modified(t) {
                    report.unwritten(
                        &below(self.judge.at, &e.path),
                        format_args!("exported, but its time could not be set: {why}"),
                    );
                }
            }
            None => report.say(format_args!(
                "{}: mtime {sec}.{nsec:09} is out of this host's range; not set",
                host_shown(to)
            )),
        }
    }

    /// The names beside @to for what is saved of @e, but for those that an entry
    /// of the image has.
    fn places(&self, e: &Entry, to: &Path) -> impl Iterator<Item = Place> + '_ {
        let dir = to.parent().unwrap_or(self.dir).to_path_buf();
        // it is UTF-8: host_path() makes it of a string
        let name = to.file_name().unwrap_or_default().to_string_lossy();
        let name = name.into_owned();
        let above = self.names.planned(parent(&e.path)).into_owned();
        (1..=MAX_FREE_NAMES).filter_map(move |n| {
            let this = part_name(&name, n);
            let taken = self.names.is_taken(&joined(&above, &this));
            (!taken).then(|| {
                let shown = host_shown(Path::new(&this));
                let first = host_shown(Path::new(&part_name(&name, 1)));
                Place {
                    path: dir.join(&this),
                    told: match n {
                        1 => shown,
                        _ => format!("{shown} ({first} is taken)"),
                    },
                }
            })
        })
    }

    /// A new file for the parts of @e beside @to, under a name no entry of the
    /// image has. None if there can be none, as on a disk that takes only short
    /// names. A full one is an error: it would take no other name, and all of @e be read for
    /// nothing.
    fn part_file(&self, e: &Entry, to: &Path) -> io::Result<Option<(Place, Box<dyn Out>)>> {
        for place in self.places(e, to) {
            match (self.create)(&place.path) {
                Ok(out) => return Ok(Some((place, out))),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) if is_full(&e) => return Err(e),
                Err(_) => return Ok(None),
            }
        }
        Ok(None)
    }
}

/// Nothing of a file is exported; @say adds to why.
fn bad(lost: &Lost, say: impl FnOnce(String) -> String) -> Failed {
    // only what has a verdict comes here
    let verdict = lost.verdict().unwrap_or(Verdict::Damaged);
    Failed::Bad(verdict, None, say(lost.skipped()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ended;
    use crate::judge::DOUBTFUL_NAMES;
    use crate::out::create;
    use crate::test_tree::{PIECE, Scratch, TestTree, disk_with};
    use std::cell::RefCell;
    use std::time::{Duration, UNIX_EPOCH};

    const WHOLE: How = How {
        rescue: false,
        all: false,
        strict: false,
    };
    const RESCUE: How = How {
        rescue: true,
        all: true,
        ..WHOLE
    };

    const STRICT: How = How {
        strict: true,
        ..WHOLE
    };

    /// An export of @img to @to: the exit code, and what it said.
    fn exported_by(create: &Create<'_>, img: &TestTree, to: &Scratch) -> (i32, String) {
        ended(|report| export(img, create, &[], &to.0, WHOLE, report))
    }

    fn rescued(img: &TestTree, to: &Scratch) -> (i32, String) {
        ended(|report| export(img, &create, &[], &to.0, RESCUE, report))
    }

    fn exported(img: &TestTree, to: &Scratch) -> (i32, String) {
        exported_by(&create, img, to)
    }

    /// @said a line each, without the `bcw: ` that all but the last words have.
    fn lines(said: &str) -> Vec<&str> {
        said.lines()
            .map(|l| l.strip_prefix("bcw: ").unwrap_or(l))
            .collect()
    }

    const UNCHECKED: &str = "These files were copied, but could not be checked:";
    const AGAIN: &str =
        "To save what can be read of the skipped files, run it again with --rescue.";

    /// The list in @to.
    fn list(to: &Scratch) -> Vec<String> {
        let text = String::from_utf8(to.read("bcw-skipped.txt")).unwrap();
        text.lines().map(str::to_owned).collect()
    }

    #[test]
    fn r2_r3_a_damaged_file_is_skipped_and_named() {
        let to = Scratch::new("unreadable");
        let img = TestTree::new()
            .dir("d")
            .file("d/a", b"one")
            .file_cut("d/b", b"two", 0)
            .file("d/c", b"three")
            .file("z", b"four");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcw-skipped.txt", "d/", "d/a", "d/c", "z"]);
        assert_eq!(to.read("d/c"), b"three");
        assert_eq!(
            list(&to),
            ["not read: /d/b: damaged: reading file data: EIO"]
        );
        let lines = lines(&said);
        assert_eq!(
            lines,
            [
                "not read: /d/b: damaged: reading file data: EIO",
                "Export finished with errors.",
                "  3 files copied",
                "  1 damaged file skipped",
                "  (list: bcw-skipped.txt)",
                "To save what can be read of the skipped file, run it again with --rescue.",
            ]
        );
    }

    #[test]
    fn a_directory_or_an_inode_that_cannot_be_read_does_not_end_the_export() {
        let to = Scratch::new("dir");
        let img = TestTree::new()
            .no_inode("a")
            .dir("bad")
            .file("bad/early", b"1")
            .cut_dir("bad")
            .dir("good")
            .file("good/f", b"2")
            .loop_to("good/up", "good");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(
            to.holds(),
            [
                "bad/",
                "bad/early",
                "bcw-skipped.txt",
                "good/",
                "good/f",
                "good/up/"
            ]
        );
        assert!(
            said.starts_with("bcw: not read: /a: unreadable: inode 1:"),
            "{said}"
        );
        assert!(said.contains("\nbcw: not read: /bad: unreadable: reading a directory: EIO\n"));
        assert!(said.contains(
            "\n  1 damaged file skipped\n  \
             2 folders that may hold more files than were found\n  (list: bcw-skipped.txt)\n"
        ));
    }

    /// @len bytes, none of them zero.
    fn data(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8 + 1).collect()
    }

    #[test]
    fn r2_nothing_of_a_damaged_file_is_copied_unless_asked_for() {
        let img = TestTree::new()
            .file_cut("large", &data(3 * PIECE), 2 * PIECE)
            .file_bad("small", &data(PIECE), 512, &[7])
            .file("z", b"good");
        let to = Scratch::new("damaged");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcw-skipped.txt", "z"]);
        assert_eq!(
            lines(&said),
            [
                "not read: /large: damaged: reading file data: EIO",
                "not read: /small: damaged: reading file data: EIO",
                "Export finished with errors.",
                "  1 file copied",
                "  2 damaged files skipped",
                "  (list: bcw-skipped.txt)",
                AGAIN,
            ]
        );
    }

    #[test]
    fn r4_r6_a_rescued_file_has_all_that_can_be_read_at_its_place() {
        const EXTENT: usize = 512;
        for (name, len, bad) in [
            ("small-first", PIECE - 9, &[0][..]),
            ("small-middle", PIECE - 9, &[3, 4]),
            ("small-last", PIECE - 9, &[7]),
            ("large-first", 3 * PIECE + 9, &[0]),
            ("large-middle", 3 * PIECE + 9, &[8, 12]),
            ("large-last", 3 * PIECE + 9, &[24]),
            ("large-all-over", 3 * PIECE + 9, &[1, 9, 10, 23]),
        ] {
            let whole = data(len);
            let mut want = whole.clone();
            for b in bad {
                want[b * EXTENT..len.min((b + 1) * EXTENT)].fill(0);
            }
            let missing = want.iter().filter(|&&b| b == 0).count();
            let to = Scratch::new(name);
            let img = TestTree::new()
                .file_bad("f", &whole, EXTENT, bad)
                .file("g", b"good")
                .file("h", &whole);
            let (code, said) = rescued(&img, &to);
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["bcw-skipped.txt", "f.incomplete", "g", "h"]);
            assert!(to.read("f.incomplete") == want, "{name}");
            assert!(to.read("h") == whole, "{name}");
            let part = to.0.join("f.incomplete");
            let line = format!(
                "not read: /f: damaged: reading file data: EIO; {missing} of its {len} bytes are \
                 missing, the rest is in f.incomplete, with zeroes in their place"
            );
            assert_eq!(list(&to), [&*line]);
            assert_eq!(
                lines(&said),
                [
                    &*line,
                    "Export finished with errors.",
                    "  2 files copied",
                    "  1 damaged file saved as NAME.incomplete, as far as it can be read",
                    "  (list: bcw-skipped.txt)",
                ]
            );
            let time = std::fs::metadata(part).unwrap().modified().unwrap();
            assert_eq!(time, UNIX_EPOCH + Duration::from_secs(1));
        }
    }

    #[test]
    fn r4_a_rescue_tells_the_files_of_which_nothing_is_left() {
        let to = Scratch::new("nothing");
        let img = TestTree::new()
            .file_cut("a", &data(3 * PIECE), 0)
            .file_cut("b", b"small", 0)
            .file_bad("c", &data(PIECE), 1024, &[2]);
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcw-skipped.txt", "c.incomplete"]);
        assert!(said.contains("/a: damaged: reading file data: EIO\n"));
        assert!(said.ends_with(
            "\n  1 damaged file saved as NAME.incomplete, as far as it can be read\n  \
             2 damaged files skipped\n  (list: bcw-skipped.txt)\n"
        ));
    }

    #[test]
    fn r2_r4_a_file_whose_extents_are_wrong_is_damaged_though_all_of_it_was_read() {
        for (len, bad, gone, up_to) in [
            (PIECE, &[][..], 1024, 1024),
            (100, &[], 1 << 20, 100),
            (3 * PIECE, &[], 1024, 1024),
            (3 * PIECE, &[], 0, 0),
            (3 * PIECE, &[2, 3], 1024, 2048),
            (3 * PIECE, &[], 9 * PIECE as u64, 3 * PIECE),
        ] {
            let whole = data(len);
            let img = TestTree::new()
                .file_bad("f", &whole, 512, bad)
                .doubtful("f", gone)
                .file("g", &whole);
            let to = Scratch::new("doubt");
            let (code, said) = exported(&img, &to);
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["bcw-skipped.txt", "g"]);
            assert!(said.contains("  1 damaged file skipped"), "{said}");

            let to = Scratch::new("doubt-rescue");
            let (code, said) = rescued(&img, &to);
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["bcw-skipped.txt", "f.incomplete", "g"]);
            let mut want = whole.clone();
            bad.iter().for_each(|b| want[b * 512..][..512].fill(0));
            assert!(to.read("f.incomplete") == want);
            let missing =
                format!("up to {up_to} of its {len} bytes are missing, nobody can say where; ");
            let missing = if up_to == 0 { "" } else { &missing };
            let line = format!(
                "its extents are wrong; {missing}what was read is in f.incomplete, and some of it \
                 may be wrong or at a wrong place\n"
            );
            assert!(said.contains(&line), "{said}");
        }
    }

    /// create(), but that a file's length cannot be set.
    fn no_room_at_the_end(path: &Path) -> io::Result<Box<dyn Out>> {
        struct Full(Box<dyn Out>);
        impl Out for Full {
            fn write(&mut self, data: &[u8]) -> io::Result<()> {
                self.0.write(data)
            }

            fn skip(&mut self, len: u64) {
                self.0.skip(len);
            }

            fn finish(self: Box<Self>) -> io::Result<File> {
                Err(io::ErrorKind::StorageFull.into())
            }
        }
        let part_of_a_large_one = ["a.incomplete", "b.incomplete", "c.incomplete"];
        match part_of_a_large_one.iter().any(|part| path.ends_with(part)) {
            true => Ok(Box::new(Full(create(path)?))),
            false => create(path),
        }
    }

    #[test]
    fn a_file_that_the_target_did_not_take_at_its_end_is_not_left_there() {
        struct Lost(Box<dyn Out>);
        impl Out for Lost {
            fn write(&mut self, data: &[u8]) -> io::Result<()> {
                self.0.write(data)
            }

            fn skip(&mut self, len: u64) {
                self.0.skip(len);
            }

            fn finish(self: Box<Self>) -> io::Result<File> {
                Err(io::ErrorKind::ConnectionReset.into())
            }
        }
        let lost = |path: &Path| -> io::Result<Box<dyn Out>> {
            let out = create(path)?;
            match path.to_string_lossy().contains("lost") {
                true => Ok(Box::new(Lost(out))),
                false => Ok(out),
            }
        };
        let img = TestTree::new()
            .file("a-lost", b"small")
            .file("b-lost", &data(3 * PIECE))
            .file("z", b"1");
        let to = Scratch::new("at-its-end");
        let (code, said) = exported_by(&lost, &img, &to);
        assert_eq!(code, 3, "{said}");
        assert_eq!(to.holds(), ["bcw-skipped.txt", "z"]);
        assert_eq!(said.matches("not written: /").count(), 2, "{said}");
    }

    #[test]
    fn a_damaged_file_with_a_size_the_disk_has_no_room_for_does_not_end_the_export() {
        let img = TestTree::new()
            .file_cut("a", &data(3 * PIECE), 0)
            .file_cut("b", &data(3 * PIECE), PIECE)
            .file("c", &data(3 * PIECE))
            .doubtful("c", 0)
            .file("z", b"1");
        let to = Scratch::new("no-room");
        let (code, said) =
            ended(|report| export(&img, &no_room_at_the_end, &[], &to.0, RESCUE, report));
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcw-skipped.txt", "z"]);
        let lines = lines(&said);
        assert_eq!(lines[0], "not read: /a: damaged: reading file data: EIO");
        for (line, name) in lines[1..3].iter().zip(["b", "c"]) {
            assert!(line.starts_with(&format!("not read: /{name}: damaged: ")));
            assert!(line.contains("; its size of 12288 bytes may be wrong too, and has no room"));
        }
        assert_eq!(lines[5], "  3 damaged files skipped");
    }

    #[test]
    fn a_rescue_of_an_intact_image_is_an_export() {
        let to = Scratch::new("rescue-intact");
        let img = TestTree::new()
            .file("a", &data(2 * PIECE))
            .file("b", b"small")
            .file("empty", b"");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 0, "{said}");
        assert_eq!(to.holds(), ["a", "b", "empty"]);
        assert_eq!(said, "bcw: Export finished. 3 files copied.\n");
    }

    #[test]
    fn r1_r2_nothing_below_a_directory_with_doubtful_names_is_trusted() {
        let img = TestTree::new()
            .file("a", b"1")
            .dir("d")
            .doubtful_dir("d")
            .file("d/b", b"2")
            .dir("d/e")
            .file("d/e/c", &data(3 * PIECE))
            .dir("f")
            .file("f/g", b"4");
        let to = Scratch::new("names");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6);
        assert_eq!(
            to.holds(),
            [
                "a",
                "bcw-skipped.txt",
                "d/",
                "d/b",
                "d/e/",
                "d/e/c",
                "f/",
                "f/g"
            ]
        );
        assert_eq!(said.matches("bcw: not read: ").count(), 1, "{said}");
        assert!(to.read("d/e/c") == data(3 * PIECE));
        let list = list(&to);
        assert_eq!(list[1], UNCHECKED);
        for (line, file) in list[2..].iter().zip(["/d/b", "/d/e/c"]) {
            let why = "the index that leads to it is damaged (names)";
            assert_eq!(*line, format!("not verified: {file}: {why}"));
        }
        assert!(said.contains(
            "\n  4 files copied\n  1 folder that may hold more files than were found\n  \
             (list: bcw-skipped.txt)\nPart of the disk's index is damaged. 2 files were copied \
             that could not be checked, and files may be missing.\nRescue"
        ));

        for (img, at) in [
            (&img, "d/e"),
            (
                &TestTree::new().dir("d").file("d/b", b"2").doubtful_dir(""),
                "d",
            ),
        ] {
            let path: Vec<_> = at.split('/').map(|c| c.as_bytes().to_vec()).collect();
            let to = Scratch::new("names-above");
            let (code, said) = ended(|report| export(img, &create, &path, &to.0, WHOLE, report));
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds().len(), 2, "the file and the list");
        }
    }

    #[test]
    fn r1_a_file_that_its_damaged_inode_makes_something_else_is_named() {
        let to = Scratch::new("kind");
        let img = TestTree::new()
            .bad_symlink("a")
            .doubtful("a", 0)
            .listed_as("a", Kind::File)
            .symlink("b", "g")
            .dir("d")
            .doubtful("d", 0)
            .dir("e")
            .doubtful("e", 0)
            .file("e/f", b"1")
            // only its part of the index is damaged: its folder says that it is one too
            .dir("h")
            .unverified("h")
            .file("g", b"1");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        let lines = lines(&said);
        assert_eq!(
            lines[0],
            "not read: /a: damaged: its extents are wrong; its folder says that it is a file, and its inode that it is a symlink"
        );
        assert_eq!(lines[1], format!("not read: /d: {DOUBTFUL_NAMES}"));
        assert_eq!(lines[2], "Export finished with errors.");
        assert_eq!(
            to.holds(),
            ["bcw-skipped.txt", "d/", "e/", "e/f", "g", "h/"]
        );
    }

    #[test]
    fn a_symlink_is_none_of_the_files_that_cannot_be_verified() {
        let img = || TestTree::new().file("a", b"1").symlink("l", "a");
        for (img, code) in [
            (img(), 0),
            (img().unverified("l"), 0),
            (img().doubtful("l", 0), 0),
            (img().doubtful_dir(""), 6),
        ] {
            let to = Scratch::new("symlinks");
            let (got, said) = exported(&img, &to);
            assert_eq!(got, code, "{said}");
            assert!(list(&to).contains(&"not supported: /l: a symlink".into()));
            assert!(
                said.contains("\n  1 symlink or special file left out: not supported yet"),
                "{said}"
            );
            assert!(!said.contains(" /l: the index"), "{said}");
        }
        // its directory calls it a file: that is what may be lost
        let img = img().unverified("l").listed_as("l", Kind::File);
        let (code, said) = exported(&img, &Scratch::new("no-symlink"));
        assert_eq!(code, 6, "{said}");
        assert!(said.contains("\n  1 damaged file skipped\n"), "{said}");
    }

    #[test]
    fn r2_a_file_whose_change_was_not_finished_is_skipped_and_not_called_damaged() {
        let img = || TestTree::new().file("a", b"1").file("b", b"2").moved("b");
        let to = Scratch::new("moved");
        let (code, said) = exported(&img(), &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["a", "bcw-skipped.txt"]);
        assert!(said.starts_with("bcw: not finished: /b: a part was being cut out of it "));
        assert!(said.ends_with(
            "\n  1 file copied\n  \
             1 file skipped: its last change was not finished when the disk was unplugged\n  \
             (list: bcw-skipped.txt)\n\
             To save what can be read of the skipped file, run it again with --rescue.\n"
        ));
        assert!(!said.contains("damage"), "{said}");

        let to = Scratch::new("moved-rescue");
        let (code, said) = rescued(&img(), &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["a", "b.incomplete", "bcw-skipped.txt"]);
        assert!(said.contains("\n  1 file saved as NAME.incomplete: its last change was not "));
    }

    #[test]
    fn r4_a_rescue_saves_what_its_folder_says_is_something_else() {
        let to = Scratch::new("kind-rescue");
        let img = TestTree::new()
            .file("a", b"one")
            .listed_as("a", Kind::Fifo)
            .dir("d")
            .listed_as("d", Kind::File)
            .file("d/b", b"two");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["a.incomplete", "bcw-skipped.txt", "d/", "d/b"]);
        assert_eq!(to.read("a.incomplete"), b"one");
    }

    #[test]
    fn r1_a_symlink_whose_target_is_damaged_is_named_as_that() {
        let img = TestTree::new()
            .file("a", b"1")
            .symlink("empty", "")
            .bad_symlink("l")
            .symlink("m", "a");
        for how in [
            WHOLE,
            How {
                all: false,
                ..RESCUE
            },
        ] {
            let to = Scratch::new("bad-symlink");
            let (code, said) = ended(|report| export(&img, &create, &[], &to.0, how, report));
            assert_eq!(code, 6, "{said}");
            let lines = lines(&said);
            assert_eq!(
                lines[0],
                "not read: /empty: damaged: a symlink without a target"
            );
            assert_eq!(lines[1], "not read: /l: damaged: reading file data: EIO");
            assert!(!said.contains("not supported: /"), "{said}");
            let link = "not supported: /m: a symlink".to_owned();
            assert_eq!(list(&to).contains(&link), !how.rescue);
            assert!(said.contains("\n  2 damaged files skipped\n"), "{said}");
        }
    }

    #[test]
    fn what_may_be_on_a_missing_disk_is_not_said_to_be_damaged() {
        let img = TestTree::new()
            .file_cut("a", b"one", 0)
            .file_cut("b", &data(3 * PIECE), PIECE)
            .file("c", b"3")
            .unverified("c")
            .without_a_disk();
        for how in [WHOLE, RESCUE] {
            let to = Scratch::new("no-disk");
            ended(|report| export(&img, &create, &[], &to.0, how, report));
            let list = list(&to);
            assert_eq!((list.len(), &*list[2]), (4, UNCHECKED));
            for line in list.iter().filter(|line| *line != UNCHECKED) {
                let may = line.matches("damaged, or on the missing disk").count();
                assert_eq!(may, line.matches("damaged").count(), "{line}");
                assert_eq!(may, 1, "{line}");
            }
        }
    }

    #[test]
    fn a_file_that_could_not_be_checked_is_copied_and_named_in_a_part_of_the_list() {
        const INDEX: &str = "the index that leads to it is damaged (inodes)";
        let large = data(3 * PIECE);
        let img = TestTree::new()
            .file("a", b"1")
            .unverified("a")
            .file_cut("b", &large, PIECE)
            .unverified("b")
            .file("c", &large)
            .unverified("c");
        for create in [&create as &Create<'_>, &no_part] {
            let to = Scratch::new("unverified");
            let (code, said) = exported_by(create, &img, &to);
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["a", "bcw-skipped.txt", "c"]);
            assert_eq!(to.read("a"), b"1");
            assert!(to.read("c") == large);
            assert_eq!(
                list(&to),
                [
                    "not read: /b: damaged: reading file data: EIO".into(),
                    UNCHECKED.into(),
                    format!("not verified: /a: {INDEX}"),
                    format!("not verified: /c: {INDEX}"),
                ]
            );
            assert!(!said.contains("not verified"), "{said}");
            assert!(said.contains(
                "\n  2 files copied\n  1 damaged file skipped\n  (list: bcw-skipped.txt)\n\
                 Part of the disk's index is damaged. 2 files were copied that could not be \
                 checked.\nRescue"
            ));
        }

        let to = Scratch::new("unverified-rescue");
        let (_, said) = rescued(&img, &to);
        assert_eq!(to.holds(), ["a", "b.incomplete", "bcw-skipped.txt", "c"]);
        assert!(said.contains(&format!(
            "EIO; {INDEX}; up to {} of its {} bytes are missing, nobody can say where; ",
            2 * PIECE,
            3 * PIECE
        )));
    }

    #[test]
    fn a_file_whose_size_may_be_wrong_and_has_no_room_does_not_end_the_export() {
        let img = || {
            TestTree::new()
                .file("a", &data(3 * PIECE))
                .file("z", b"1")
                .unverified("z")
        };
        let full = disk_with(PIECE, io::ErrorKind::StorageFull);
        let to = Scratch::new("no-room-unverified");
        let (code, said) = exported_by(&no_room_at_the_end, &img().unverified("a"), &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcw-skipped.txt", "z"]);
        assert!(list(&to)[0].contains("; its size of 12288 bytes may be wrong too, and has no "));
        assert!(said.contains("\n  1 damaged file skipped\n"), "{said}");
        // if only the names are in doubt, its size is right, and the disk is full
        let to = Scratch::new("no-room-names");
        let (code, said) = exported_by(&full, &img().doubtful_dir(""), &to);
        assert_eq!(code, 3, "{said}");
    }

    #[test]
    fn r7_a_rescue_leaves_the_file_there_that_has_the_name_of_a_bad_one() {
        let to = Scratch::new("only-there");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("f"), b"mine").unwrap();
        let img = TestTree::new().file_bad("f", &data(3 * PIECE), 512, &[3]);
        let how = How {
            all: false,
            ..RESCUE
        };
        let (code, said) = ended(|report| export(&img, &create, &[], &to.0, how, report));
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcw-skipped.txt", "f", "f.incomplete"]);
        assert_eq!(to.read("f"), b"mine");
    }

    #[test]
    fn r4_r7_a_rescue_goes_into_the_folder_of_the_export_before() {
        const ONLY: How = How {
            all: false,
            ..RESCUE
        };
        let large = data(3 * PIECE);
        let img = TestTree::new()
            .file("a", b"1")
            .file_cut("b", b"two", 0)
            .symlink("l", "a")
            .dir("d")
            .file("d/good", &large)
            .file_bad("d/bad", &large, 512, &[3])
            .file_cut("d/none", &large, 0)
            .file("d/unchecked", b"2")
            .unverified("d/unchecked")
            .dir("e")
            .file("e/good", b"1");
        for before in [0, 1, 2] {
            let to = Scratch::new("only");
            if before > 0 {
                exported(&img, &to);
            }
            let rescue = || ended(|report| export(&img, &create, &[], &to.0, ONLY, report));
            if before == 2 {
                rescue();
            }
            let held = to.holds();
            let (code, said) = rescue();
            assert_eq!(code, 6, "{said}");
            let mut new = to.holds();
            new.retain(|p| !held.contains(p));
            let want: &[&str] = match before {
                0 => &["bcw-skipped.txt", "d/", "d/bad.incomplete"],
                1 => &["bcw-skipped-2.txt", "d/bad.incomplete"],
                _ => &["bcw-skipped-3.txt", "d/bad.incomplete-2"],
            };
            assert_eq!(new, want);
            assert_eq!(
                said.contains("is in d/bad.incomplete-2 (")
                    || said.contains("bad.incomplete is taken)"),
                before == 2,
                "{said}"
            );
            let mut want = large.clone();
            want[3 * 512..4 * 512].fill(0);
            assert!(to.read("d/bad.incomplete") == want);
            assert!(said.contains(
                "\n  1 damaged file saved as NAME.incomplete, as far as it can be read\n  \
                 2 damaged files skipped\n  4 other files left out: "
            ));
            assert!(
                !said.contains("the disk's index"),
                "it has copied none: {said}"
            );
            assert!(!said.contains("not supported"), "{said}");
        }
    }

    #[test]
    fn r7_a_rescued_part_takes_no_name_of_the_image_s_or_of_a_file_that_is_there() {
        let to = Scratch::new("part-names");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("a.incomplete"), b"mine").unwrap();
        let bad = data(PIECE);
        let img = TestTree::new()
            .file_bad("a", &bad, 512, &[1])
            .file_bad("b", &bad, 512, &[1])
            .file("B.incomplete", b"the image's own")
            .file_bad("c", &bad, 512, &[1])
            .no_inode("C.incomplete")
            .file_bad("d", &bad, 512, &[1])
            .file("d.incomplete", b"");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(
            to.holds(),
            [
                "B.incomplete",
                "a.incomplete",
                "a.incomplete-2",
                "b.incomplete-2",
                "bcw-skipped.txt",
                "c.incomplete-2",
                "d.incomplete",
                "d.incomplete-2"
            ]
        );
        assert_eq!(to.read("a.incomplete"), b"mine");
        assert_eq!(to.read("B.incomplete"), b"the image's own");
    }

    #[test]
    fn a_part_s_name_is_compared_folded_whole() {
        // a sigma ends the name as `\u{3c2}`, and is `\u{3c3}` before `.incomplete`
        let to = Scratch::new("sigma");
        let img = TestTree::new()
            .file_cut("\u{391}\u{3a3}", &[7; 3 * PIECE], PIECE)
            .file("\u{391}\u{3a3}.incomplete", b"the image's own")
            .file("z", b"1");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.read("\u{391}\u{3a3}.incomplete"), b"the image's own");
        let part = to.read("\u{391}\u{3a3}.incomplete-2");
        assert_eq!(part[..PIECE], [7; PIECE]);
        assert_eq!(part[PIECE..], [0; 2 * PIECE]);
        assert_eq!(to.holds().len(), 4);
    }

    /// create(), which tells every path, and makes a file at @taken with it.
    fn while_somebody_makes<'a>(
        made: &'a RefCell<Vec<String>>,
        taken: Option<PathBuf>,
    ) -> impl Fn(&Path) -> io::Result<Box<dyn Out>> + 'a {
        move |path| {
            let out = create(path)?;
            if let Some(taken) = &taken {
                std::fs::write(taken, b"somebody's")?;
            }
            let name = path.file_name().unwrap().to_str().unwrap();
            made.borrow_mut().push(name.into());
            Ok(out)
        }
    }

    #[test]
    fn a_file_gets_its_name_when_it_is_whole() {
        let to = Scratch::new("pieces");
        let made = RefCell::default();
        let large = [7; PIECE + 1];
        let img = TestTree::new()
            .file("empty", b"")
            .file("large", &large)
            .file("small", &[7; PIECE]);
        let (code, said) = exported_by(&while_somebody_makes(&made, None), &img, &to);
        assert_eq!(code, 0, "{said}");
        let parts = ["empty", "large", "small"].map(|name| format!("{name}.incomplete"));
        assert_eq!(made.into_inner(), parts);
        assert_eq!(to.holds(), ["empty", "large", "small"]);
        assert_eq!(to.read("large"), large);
        let time = std::fs::metadata(to.0.join("large")).unwrap().modified();
        assert_eq!(time.unwrap(), UNIX_EPOCH + Duration::from_secs(1));
    }

    #[test]
    fn a_whole_file_whose_name_was_taken_meanwhile_keeps_the_part_s() {
        let to = Scratch::new("taken");
        let made = RefCell::default();
        let img = TestTree::new().file("f", &[7; 2 * PIECE]);
        let taken = while_somebody_makes(&made, Some(to.0.join("f")));
        let (code, said) = exported_by(&taken, &img, &to);
        assert_eq!(code, 3, "{said}");
        assert_eq!(to.read("f"), b"somebody's");
        assert_eq!(to.read("f.incomplete"), [7; 2 * PIECE]);
        let part = to.0.join("f.incomplete").display().to_string();
        let lines = lines(&said);
        assert!(
            lines[0].starts_with(&format!(
                "not written: /f: all of it is in {part}, which could not be renamed: "
            )),
            "{said}"
        );
        assert_eq!(
            lines[1..],
            [
                "Export finished with errors.",
                "  1 problem with writing to the target",
                "  (list: bcw-skipped.txt)"
            ]
        );
    }

    #[test]
    fn a_file_that_could_not_be_checked_is_so_too_under_the_name_of_a_part() {
        const INDEX: &str = "the index that leads to it is damaged (inodes)";
        for size in [7, 2 * PIECE] {
            let to = Scratch::new("unnamed");
            let img = TestTree::new().file("f", &data(size)).unverified("f");
            // no name can be given to a part that is gone
            let gone = |path: &Path| {
                let out = create(path)?;
                if path.ends_with("f.incomplete") {
                    std::fs::rename(path, path.with_extension("moved"))?;
                }
                Ok(out)
            };
            let (code, said) = exported_by(&gone, &img, &to);
            assert_eq!(code, 3, "{said}");
            assert!(said.starts_with("bcw: not written: /f: all of it is in "));
            assert!(said.contains(". 1 file was copied that could not be checked."));
            let list = list(&to);
            assert!(list[0].starts_with("not written: /f: all of it is in "));
            let unchecked = [UNCHECKED.into(), format!("not verified: /f: {INDEX}")];
            assert_eq!(list[1..], unchecked);
        }
    }

    #[test]
    fn a_large_file_that_is_there_already_ends_the_export_before_it_is_read() {
        let to = Scratch::new("there");
        let made = RefCell::default();
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("f"), b"mine").unwrap();
        let img = TestTree::new().file("f", &[7; 2 * PIECE]).file("g", b"1");
        let (code, said) = exported_by(&while_somebody_makes(&made, None), &img, &to);
        assert_eq!(code, 3, "{said}");
        assert_eq!(made.into_inner(), [""; 0]);
        assert_eq!(to.holds(), ["f"]);
        assert_eq!(to.read("f"), b"mine");
    }

    const KILLED: &str = "BCW_TEST_EXPORT_KILLED";
    const KILLED_AT: &str = "BCW_TEST_EXPORT_KILLED_AT";

    /// The other process of the next test: it writes the first piece of `f`, or
    /// nothing of the small `s`, then waits to be killed. Without its variables it is
    /// no test.
    #[test]
    fn killed_half_way() {
        let (Some(dir), Ok(at)) = (std::env::var_os(KILLED), std::env::var(KILLED_AT)) else {
            return;
        };
        struct Stuck(Box<dyn Out>, u32);
        impl Out for Stuck {
            fn write(&mut self, data: &[u8]) -> io::Result<()> {
                if self.1 == 0 {
                    std::thread::sleep(Duration::from_secs(60));
                }
                self.1 = self.1.saturating_sub(1);
                self.0.write(data)
            }

            fn skip(&mut self, len: u64) {
                self.0.skip(len);
            }

            fn finish(self: Box<Self>) -> io::Result<File> {
                self.0.finish()
            }
        }
        let img = TestTree::new()
            .file("a", b"1")
            .file("f", &[7; 3 * PIECE])
            .file("s", b"small")
            .file("z", b"1");
        let stuck = |path: &Path| -> io::Result<Box<dyn Out>> {
            let writes = match path.file_stem().unwrap().to_str() == Some(&at) {
                true => u32::from(at == "f"),
                false => u32::MAX,
            };
            Ok(Box::new(Stuck(create(path)?, writes)))
        };
        let _ = ended(|report| export(&img, &stuck, &[], dir.as_ref(), WHOLE, report));
    }

    #[test]
    fn a_killed_export_leaves_no_part_under_the_file_s_name() {
        for (at, size, holds) in [
            ("f", PIECE, &["a", "f.incomplete"][..]),
            ("s", 0, &["a", "f", "s.incomplete"]),
        ] {
            let to = Scratch::new("killed");
            let mut other = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "export::tests::killed_half_way"])
                .env(KILLED, &to.0)
                .env(KILLED_AT, at)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let has = |name: &str| {
                std::fs::metadata(to.0.join(name)).is_ok_and(|m| m.len() == size as u64)
            };
            for _ in 0..3000 {
                if has(at) || has(&format!("{at}.incomplete")) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            other.kill().unwrap();
            other.wait().unwrap();
            assert_eq!(to.holds(), holds);

            // what it left is in nobody's way
            let part = format!("{at}.incomplete");
            let left = to.read(&part);
            let img = TestTree::new().file(at, b"again");
            if at == "s" {
                assert_eq!(exported(&img, &to).0, 0);
                assert_eq!(to.read(at), b"again");
            }
            assert_eq!(to.read(&part), left);
        }
    }

    #[test]
    fn a_huge_size_takes_neither_time_nor_room() {
        const HUGE: u64 = 1 << 42;
        let img = TestTree::new()
            .file("a", b"one")
            .file("b", &data(3 * PIECE))
            .size_is("b", HUGE)
            .file("c", b"three");
        for (img, code, held) in [
            (img, 0, "b"),
            (
                TestTree::new()
                    .file_bad("b", &data(3 * PIECE), 512, &[0])
                    .size_is("b", HUGE),
                6,
                "b.incomplete",
            ),
        ] {
            let to = Scratch::new("huge");
            let (got, said) = rescued(&img, &to);
            assert_eq!(got, code, "{said}");
            let huge = std::fs::metadata(to.0.join(held)).unwrap();
            assert_eq!(huge.len(), HUGE);
            #[cfg(unix)]
            assert!(std::os::unix::fs::MetadataExt::blocks(&huge) < 100);
            assert!(img.reads() < 50, "{}", img.reads());
        }
    }

    /// Of a file with a hole in its middle all is where it belongs.
    #[test]
    fn a_hole_stays_as_long_as_it_is() {
        let mut data = data(9 * PIECE + 100);
        data[2 * PIECE + 7..6 * PIECE + 9].fill(0);
        let img = TestTree::new()
            .file("f", &data)
            .hole("f", 2 * PIECE + 7..6 * PIECE + 9);
        let to = Scratch::new("hole");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0, "{said}");
        assert!(to.read("f") == data);
        assert!(img.reads() < 10, "{}", img.reads());
    }

    /// Damage can claim any size: one that no disk takes ends nothing, if the size is in doubt.
    #[test]
    fn a_size_that_the_target_never_takes_does_not_end_the_export() {
        let img = || {
            TestTree::new()
                .file("a", &data(3 * PIECE))
                .size_is("a", u64::MAX - 5)
                .file("z", b"1")
        };
        let to = Scratch::new("no-such-size");
        let (code, said) = exported(&img().unverified("a"), &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["bcw-skipped.txt", "z"]);
        assert!(list(&to)[0].contains(" bytes may be wrong too, and has no room in the target"));
        // nothing is against its size, so it is the target that does not take it
        let to = Scratch::new("no-such-size-good");
        let (code, said) = exported(&img(), &to);
        assert_eq!(code, 3, "{said}");
        assert_eq!(to.holds(), ["bcw-skipped.txt", "z"]);
        assert!(said.starts_with("bcw: not written: /a: "), "{said}");
    }

    #[test]
    fn a_rescue_does_not_go_through_all_of_a_huge_file_whose_extents_cannot_be_read() {
        const HUGE: u64 = 1 << 42;
        let good = 100 * PIECE + PIECE / 2;
        for (blind, missing) in [
            (PIECE..good, (good - PIECE) as u64),
            // to its end and past it
            (PIECE..usize::MAX, HUGE - PIECE as u64),
        ] {
            let img = TestTree::new()
                .file_blind("f", &data(110 * PIECE), blind)
                .size_is("f", HUGE);
            let to = Scratch::new("blind");
            let (code, said) = rescued(&img, &to);
            assert_eq!(code, 6, "{said}");
            let line = format!("; {missing} of its {HUGE} bytes are missing, ");
            assert!(said.contains(&line), "{said}");
            let len = std::fs::metadata(to.0.join("f.incomplete")).unwrap().len();
            assert_eq!(len, HUGE);
            assert!(img.reads() < 100, "{}", img.reads());
        }
    }

    /// winname lets these pass: Windows holds them.
    #[test]
    fn what_a_terminal_takes_as_a_command_is_escaped_in_host_paths() {
        let name = "\u{9b}31m\u{7f}";
        let shown = "\\xc2\\x9b31m\\x7f";
        let img = TestTree::new()
            .dir(name)
            .file_cut(&format!("{name}/part"), &[7; 2 * PIECE], PIECE)
            .file(&format!("{name}/there"), b"1");
        for (create, how, line) in [
            (&create as &Create<'_>, RESCUE, "part.incomplete, "),
            (
                &disk_with(PIECE, io::ErrorKind::StorageFull),
                WHOLE,
                "there: ",
            ),
        ] {
            let to = Scratch::new("control");
            let (_, said) = ended(|report| export(&img, create, &[], &to.0, how, report));
            assert!(said.contains(shown) && said.contains(line), "{said}");
            assert!(!said.contains(['\u{9b}', '\u{7f}']), "{said}");
        }
        let to = Scratch::new("control-there");
        std::fs::create_dir_all(to.0.join(name)).unwrap();
        let (_, said) = exported(&img, &to);
        assert!(said.contains(shown), "{said}");
        assert!(!said.contains(['\u{9b}', '\u{7f}']), "{said}");
    }

    /// create() on a disk that takes no name of a part, as one of short names.
    fn no_part(path: &Path) -> io::Result<Box<dyn Out>> {
        match path.to_string_lossy().contains(".incomplete") {
            true => Err(io::ErrorKind::InvalidFilename.into()),
            false => create(path),
        }
    }

    #[test]
    fn r6_a_part_that_cannot_have_a_name_is_not_kept() {
        let img = TestTree::new()
            .file_cut("x", &[7; 2 * PIECE], PIECE)
            .file("y", &[7; 2 * PIECE])
            .file_bad("z", &[7; PIECE], 512, &[1]);
        for (how, end) in [
            (WHOLE, ": damaged: reading file data: EIO\n"),
            (
                RESCUE,
                "EIO; what could be read was not kept, as no NAME.incomplete can be made\n",
            ),
        ] {
            let to = Scratch::new("no-part");
            let made = RefCell::new(Vec::<String>::new());
            let make = |path: &Path| {
                let out = no_part(path)?;
                let name = path.file_name().unwrap().to_str().unwrap();
                made.borrow_mut().push(name.to_owned());
                Ok(out)
            };
            let (code, said) = ended(|report| export(&img, &make, &[], &to.0, how, report));
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["bcw-skipped.txt", "y"]);
            assert_eq!(said.matches(end).count(), 2, "{said}");
            // R6: not even for a moment
            assert_eq!(*made.borrow(), ["y", "bcw-skipped.txt"]);
        }
    }

    #[test]
    fn r4_r6_r7_a_file_whose_name_is_too_long_for_a_tag_is_saved_under_a_shorter_one() {
        let (x, large) = ("x".repeat(250), data(3 * PIECE));
        let name = |last: &str| format!("{x}{last}");
        let short = |tag: &str, n: usize| format!("{}{tag}", "x".repeat(n));
        let mut part = large.clone();
        part[512..1024].fill(0);
        let img = TestTree::new()
            .file_bad(&name("1.jpg")[1..], &large, 512, &[1])
            .file_bad(&name("2.jpg")[1..], &large, 512, &[1])
            .file(&name("3.jpg")[1..], &large)
            .unverified(&name("3.jpg")[1..])
            .file(&name("4.jpg")[1..], &large);
        let to = Scratch::new("long");
        let (code, said) = rescued(&img, &to);
        assert_eq!(code, 6, "{said}");
        let saved = [
            (short(".jpg.incomplete", 240), &part[..]),
            (short(".jpg.incomplete-2", 238), &part[..]),
            (name("3.jpg")[1..].to_owned(), &large[..]),
            (name("4.jpg")[1..].to_owned(), &large[..]),
        ];
        assert_eq!(to.holds().len(), saved.len() + 1, "{said}");
        for (name, data) in &saved {
            assert!(to.read(name) == *data, "{name}");
        }
        // the list has the name it had, and the one it has now
        let list = list(&to);
        for (line, (n, (now, _))) in list.iter().zip([1, 2].iter().zip(&saved)) {
            assert!(line.contains(&format!(": /{}{n}.jpg: ", &x[1..])), "{line}");
            assert!(line.contains(&format!(" is in {now}")), "{line}");
        }
    }

    #[test]
    fn what_does_not_fit_is_named_and_the_export_goes_on() {
        let img = TestTree::new()
            .file("a", &[1; PIECE])
            .file_cut("b", b"unreadable", 0)
            .file("c", &[2; 3 * PIECE])
            .file("d", b"small");
        for full in [io::ErrorKind::StorageFull, io::ErrorKind::QuotaExceeded] {
            let to = Scratch::new("full");
            let (code, said) = exported_by(&disk_with(2 * PIECE + 9, full), &img, &to);
            assert_eq!(code, 3, "{said}");
            // small as it is, there is room for it
            assert_eq!(to.holds(), ["a", "d"]);
            let c = to.0.join("c").display().to_string();
            let lines = lines(&said);
            assert!(lines[0].starts_with("not read: /b: "), "{said}");
            assert!(lines[1].starts_with(&format!("not written: /c: {c}: ")));
            assert!(lines[1].ends_with("; the target is full"), "{said}");
            let end = [
                "Export finished with errors.",
                "  2 files copied",
                "  1 damaged file skipped",
                "  1 file or folder not copied: the target did not take it",
            ];
            assert_eq!(lines[2..6], end);
            assert!(
                lines[6].starts_with("  (the list of them could not be written: "),
                "{said}"
            );
            assert_eq!(
                lines[7],
                "Not everything fits: export what is missing to another target, or one folder at \
                 a time."
            );
            assert_eq!(lines.len(), 9);
        }
    }

    /// FAT32 calls itself full when a file gets larger than it can hold, and NTFS a size past
    /// its limit a wrong parameter.
    #[test]
    fn a_target_that_takes_no_file_so_large_is_not_only_called_full() {
        const LARGE: &str = "; the target is full or cannot hold a file this large (FAT32: 4 GiB at \
                             most)\n";
        const MORE: &str = " bytes, more than the target can hold\n";
        use io::ErrorKind::{FileTooLarge, InvalidInput, StorageFull};
        for (n, (size, why, words)) in [
            (FAT32_MAX + 1, StorageFull, LARGE),
            (FAT32_MAX, StorageFull, "; the target is full\n"),
            (1 << 45, InvalidInput, MORE),
            (1 << 33, FileTooLarge, MORE),
            // not of its size
            (1 << 33, InvalidInput, "bcw: not written: /a: /"),
        ]
        .into_iter()
        .enumerate()
        {
            let img = TestTree::new()
                .file("a", &data(3 * PIECE))
                .size_is("a", size);
            let to = Scratch::new(&format!("large-{n}"));
            let (code, said) = exported_by(&disk_with(PIECE, why), &img, &to);
            assert_eq!(code, 3, "{said}");
            // a path of Windows begins with its drive
            let words = words.trim_end_matches('/');
            assert!(said.contains(words), "{size} {why}: {said}");
            assert_eq!(said.contains(MORE), words == MORE, "{said}");
        }
    }

    #[test]
    fn an_export_that_stopped_says_so_with_nothing_else_to_name() {
        let to = Scratch::new("stopped");
        let img = TestTree::new().dir("d").file("d/a", &[1; PIECE]);
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("d"), b"mine").unwrap();
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 3, "{said}");
        assert!(said.starts_with("bcw: Export stopped at /d: "), "{said}");
        assert_eq!(said.lines().count(), 1);
        assert_eq!(to.holds(), ["d"]);
    }

    /// create() on a disk that is full before the first file, or takes only the first @n.
    fn takes(n: u32) -> impl Fn(&Path) -> io::Result<Box<dyn Out>> {
        let left = std::cell::Cell::new(n);
        move |path| match left.get() {
            0 => Err(io::ErrorKind::StorageFull.into()),
            n => {
                left.set(n - 1);
                create(path)
            }
        }
    }

    #[test]
    fn a_full_disk_leaves_no_part_of_a_file_and_each_is_named_once() {
        let mut img = TestTree::new().file_cut("bad", b"b", 0);
        for n in 0..150 {
            img = img.file(&format!("f{n:03}"), &data(2 * PIECE));
        }
        let to = Scratch::new("full-many");
        let (code, said) = exported_by(&takes(1), &img, &to);
        // of what was not written, before what was not read
        assert_eq!(code, 3, "{said}");
        assert_eq!(to.holds(), ["f000"]);
        assert_eq!(said.matches("bcw: not written: /f").count(), 100);
        assert!(said.contains("bcw: not written: more, only counted from here on\n"));
        assert!(said.contains("\n  1 file copied\n"), "{said}");
        assert!(
            said.contains("\n  149 files or folders not copied: the target did not take them\n")
        );
        assert!(said.contains("\n  (the list of them could not be written: "));
        // no file was read for nothing: only the first and the bad one
        assert!(img.reads() < 10, "{}", img.reads());
    }

    #[test]
    fn a_rescue_goes_on_past_what_does_not_fit() {
        let img = TestTree::new()
            .file_bad("a", &data(3 * PIECE), 512, &[1])
            .file("b", &data(2 * PIECE))
            .file("c", b"small");
        let to = Scratch::new("full-rescue");
        let full = disk_with(PIECE, io::ErrorKind::StorageFull);
        let (code, said) = ended(|report| export(&img, &full, &[], &to.0, RESCUE, report));
        assert_eq!(code, 3, "{said}");
        assert_eq!(to.holds(), ["bcw-skipped.txt", "c"]);
        assert!(said.contains("bcw: not read: /a: "), "{said}");
        assert!(said.contains("bcw: not written: /b: "), "{said}");
        assert!(said.contains("\n  1 file copied\n"), "{said}");
    }

    /// A folder that is refused: all in it is named, and what is beside it copied.
    #[cfg(unix)]
    #[test]
    fn nothing_is_tried_in_a_folder_that_could_not_be_made() {
        // one of these makes a path that Linux does not take
        let mut img = TestTree::new().file("z", b"1");
        let mut dir = String::new();
        for _ in 0..20 {
            dir = format!("{dir}/{}", "n".repeat(250))
                .trim_start_matches('/')
                .into();
            img = img.dir(&dir);
        }
        let img = img.file(&format!("{dir}/f"), &data(3 * PIECE));
        let to = Scratch::new("no-folder");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 3, "{said}");
        let text = list(&to);
        let unmade = "n: its folder could not be made";
        assert!(!text[0].contains("could not be made"), "{}", text[0]);
        assert!(text[1..text.len() - 1].iter().all(|l| l.ends_with(unmade)));
        assert!(text[text.len() - 1].ends_with("n/f: its folder could not be made"));
        let end = format!(
            "\n  1 file copied\n  {} files or folders not copied: ",
            text.len()
        );
        assert!(said.contains(&end), "{said}");
        // no lack of room
        assert!(!said.contains("Not everything fits"), "{said}");
    }

    #[test]
    fn the_list_of_an_export_that_stopped_says_that_it_ends_there() {
        let to = Scratch::new("stopped-list");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("y"), b"mine").unwrap();
        let img = unreadable(101).file("y", b"1").file_cut("yy", b"2", 0);
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 3, "{said}");
        let text = list(&to);
        assert_eq!(
            text[0],
            "The export stopped at /y: what comes after it is not listed."
        );
        assert_eq!(text.len(), 102);
        assert!(text[101].starts_with("not read: /f100: "));
        assert!(said.contains("\nbcw: Export stopped at /y: "));
        assert!(said.contains("; nothing is overwritten, so export into an empty folder. What"));
        assert!(!said.contains("yy"));
    }

    #[test]
    fn an_existing_file_is_left_alone_and_ends_the_export() {
        let to = Scratch::new("exists");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("b"), b"mine").unwrap();
        let img = TestTree::new()
            .file("a", b"1")
            .file("b", b"2")
            .file("c", b"3");
        assert_eq!(exported(&img, &to).0, 3);
        assert_eq!(to.holds(), ["a", "b"]);
        assert_eq!(to.read("b"), b"mine");
    }

    /// Windows holds this name, Linux does not: 255 bytes are its limit.
    #[cfg(not(windows))]
    #[test]
    fn a_name_the_target_refuses_does_not_end_the_export() {
        let to = Scratch::new("name");
        let img = TestTree::new()
            .file("a", b"1")
            .file(&"\u{e9}".repeat(200), b"2")
            .file_cut("b", b"3", 0);
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 3, "{said}");
        let part = format!("{}.incomplete", "\u{e9}".repeat(122));
        assert_eq!(to.holds(), ["a", "bcw-skipped.txt", &part]);
        assert_eq!(to.read(&part), b"2");
        let lines = lines(&said);
        assert!(lines[1].starts_with("not written: /\u{e9}"), "{said}");
        assert!(lines[1].contains(": all of it is in "), "{said}");
        assert_eq!(
            lines[2..],
            [
                "Export finished with errors.",
                "  1 file copied",
                "  1 damaged file skipped",
                "  1 problem with writing to the target",
                "  (list: bcw-skipped.txt)",
                "To save what can be read of the skipped file, run it again with --rescue.",
            ]
        );
    }

    /// @n files that cannot be read, and one that can.
    fn unreadable(n: usize) -> TestTree {
        (0..n).fold(TestTree::new().file("z", b"last"), |img, i| {
            img.file_cut(&format!("f{i:03}"), b"x", 0)
        })
    }

    #[test]
    fn r3_all_failures_are_in_the_list_and_the_first_hundred_said() {
        for n in [1, 100, 101] {
            let to = Scratch::new("many");
            let (code, said) = exported(&unreadable(n), &to);
            assert_eq!(code, 6);
            assert_eq!(to.holds(), ["bcw-skipped.txt", "z"]);
            let (said, list) = (lines(&said), list(&to));
            assert_eq!(list.len(), n);
            assert_eq!(
                list[n - 1],
                format!("not read: /f{:03}: damaged: reading file data: EIO", n - 1)
            );
            assert_eq!(said[..n.min(100)], list[..n.min(100)]);
            // past the first hundred one line says that there are more
            let more = "not read: more, only counted from here on";
            assert_eq!(said.contains(&more), n > 100);
            assert_eq!(said.len(), n.min(101) + 5);
        }
    }

    #[test]
    fn the_list_overwrites_no_file() {
        let to = Scratch::new("list-taken");
        let img = unreadable(101).file("bcw-skipped.txt", b"the image's own");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6);
        assert_eq!(to.read("bcw-skipped.txt"), b"the image's own");
        assert!(said.contains("\n  101 damaged files skipped\n  (list: bcw-skipped-2.txt)\n"));
        assert!(
            to.read("bcw-skipped-2.txt")
                .starts_with(b"not read: /f000: ")
        );
    }

    #[test]
    fn the_list_has_no_name_of_the_image_s_whether_that_was_copied_or_not() {
        let to = Scratch::new("list-name");
        let img = unreadable(101)
            .file_cut("BCW-skipped.txt", b"unreadable", 0)
            .no_inode("bcw-skipped-2.txt")
            .dir("d")
            .file("d/bcw-skipped-3.txt", b"1");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6);
        assert_eq!(
            to.holds(),
            ["bcw-skipped-3.txt", "d/", "d/bcw-skipped-3.txt", "z"]
        );
        assert!(said.contains("\n  103 damaged files skipped\n  (list: bcw-skipped-3.txt)\n"));

        let to = Scratch::new("list-no-name");
        let taken = (2..=MAX_FREE_NAMES).map(|n| format!("bcw-skipped-{n}.txt"));
        let img = taken.fold(TestTree::new().no_inode("bcw-skipped.txt"), |img, n| {
            img.no_inode(&n)
        });
        let (code, said) = exported(&img.no_inode("one more"), &to);
        assert_eq!(code, 6);
        assert_eq!(to.holds(), [""; 0]);
        assert!(said.contains("\n  (the list of them could not be written: "));
        assert!(said.contains(": bcw-skipped.txt and 99 names like it are taken)\n"));
    }

    #[test]
    fn r3_links_do_not_hide_the_files_that_could_not_be_read() {
        let to = Scratch::new("links");
        let links = (0..150).fold(TestTree::new().dir("bin").dir("home"), |img, i| {
            img.symlink(&format!("bin/l{i:03}"), "f")
        });
        let img = links
            .file_cut("home/a", b"1", 0)
            .file_cut("home/b", b"2", 0);
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        let list = list(&to);
        assert!(list[0].starts_with("not read: /home/a: "), "{said}");
        assert!(list[1].starts_with("not read: /home/b: "), "{said}");
        assert_eq!(list[2], "not supported: /bin/l000: a symlink");
        assert_eq!(list.len(), 152);
        assert!(said.contains(
            "\n  2 damaged files skipped\n  \
             150 symlinks or special files left out: not supported yet\n  \
             (list: bcw-skipped.txt)\n"
        ));
    }

    #[test]
    fn a_list_that_cannot_be_written_is_said_and_changes_no_code() {
        let to = Scratch::new("list-full");
        let full = disk_with(100, io::ErrorKind::StorageFull);
        let (code, said) = exported_by(&full, &unreadable(101), &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["z"]);
        let file = to.0.join("bcw-skipped.txt").display().to_string();
        assert!(said.contains(&format!(
            "\n  101 damaged files skipped\n  (the list of them could not be written: {file}: "
        )));
    }

    #[test]
    fn a_kind_that_is_not_supported_is_counted_and_no_error() {
        let to = Scratch::new("skipped");
        let img = TestTree::new().file("a", b"1").symlink("l", "a");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0);
        assert_eq!(
            lines(&said),
            [
                "Export finished. 1 file copied.",
                "  1 symlink or special file left out: not supported yet",
                "  (list: bcw-skipped.txt)",
            ]
        );
        assert_eq!(list(&to), ["not supported: /l: a symlink"]);
        assert_eq!(to.holds(), ["a", "bcw-skipped.txt"]);
    }

    #[test]
    fn an_unreadable_top_or_with_strict_names_an_impossible_one_exports_nothing() {
        for (name, img, want, line) in [
            (
                "top",
                TestTree::new().cut_dir(""),
                6,
                "/: reading a directory: EIO",
            ),
            (
                "bad-name",
                TestTree::new()
                    .file("a", b"1")
                    .file("b:", b"2")
                    .no_inode("c"),
                7,
                "/b:: contains ':', reserved on Windows; nothing was exported, as \
                 --strict-names changes no name. Without it such names are changed, and listed",
            ),
        ] {
            let to = Scratch::new(name);
            let (code, said) = ended(|report| export(&img, &create, &[], &to.0, STRICT, report));
            assert_eq!(code, want, "{said}");
            assert_eq!(lines(&said).last(), Some(&line));
            assert!(!to.0.exists());
        }
    }

    #[test]
    fn host_paths_follow_the_image_path() {
        let p = host_path(Path::new("out"), "a/b c");
        assert_eq!(p, Path::new("out").join("a").join("b c"));
    }
}
