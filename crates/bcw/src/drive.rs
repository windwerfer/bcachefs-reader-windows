// SPDX-License-Identifier: GPL-2.0
//! The tree of an image as Windows asks for it: by paths that ignore case, in pages of a
//! directory and at any place of a file. It is asked one question after the other, and knows
//! nothing of who asks: mount.rs passes the questions on.

use crate::doubt::Verdict;
use crate::lost::Lost;
use crate::report::Report;
use crate::walk::{Entry, File, Tree, child, kind};
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcw_core::error::{Class, Error, Result};
use bcw_core::listing::{Kind, join};
use bcw_core::names::escape;
use bcw_core::winname::{Problem, folded, problem};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use winfsp::{ATTRIBUTE_DIRECTORY, ATTRIBUTE_NORMAL, FileInfo, Page, Status, entry_size};

type Answer<T> = std::result::Result<T, Status>;

/// The most names of directories that are kept in memory, and the most pieces of files.
const MAX_NAMES: usize = 200_000;
const MAX_PIECES: usize = 8;

/// What a file takes on a disk with such sectors, for Windows to show.
const SECTOR: u64 = 4096;

/// An inode of a subvolume: a SubvolInum that can be a key.
type Id = (u32, u64);

fn id(inum: SubvolInum) -> Id {
    (inum.subvol, inum.inum)
}

struct Node {
    /// Its path is from the root.
    entry: Entry,
    /// Whether it is damaged, though all of it may be read; looked for at the first read.
    bad: OnceCell<bool>,
}

impl Node {
    fn file(&self) -> File<'_> {
        (self.entry.inum, &self.entry.inode)
    }

    fn is_dir(&self) -> bool {
        self.entry.kind == Kind::Dir
    }
}

/// Why a name of a directory leads to nothing in the drive.
#[derive(Clone, Copy)]
enum Not {
    /// It is of a kind that the drive does not show.
    Shown,
    Readable,
}

struct Name {
    name: Vec<u8>,
    wide: Vec<u16>,
    /// What it leads to, once somebody asked.
    leads_to: OnceCell<std::result::Result<Rc<Node>, Not>>,
}

/// The names of a directory that Windows can hold.
struct Folder {
    /// In the order of their units.
    names: Vec<Name>,
    /// Where in `names` one is, by its folded().
    places: HashMap<String, usize>,
    /// There may be others, which could not be read.
    cut: bool,
    /// Nothing was said yet of what is in it.
    first: bool,
}

/// A piece of a file, as it was read.
struct Piece {
    file: Id,
    nth: u64,
    data: Rc<Vec<u8>>,
}

pub struct Drive<'a, 'r> {
    img: &'a dyn Tree,
    report: &'a mut Report<'r>,
    files: HashMap<u64, Rc<Node>>,
    opened: u64,
    folders: HashMap<Id, Rc<Folder>>,
    /// How many names are in `folders`.
    names: usize,
    pieces: VecDeque<Piece>,
    /// Of what is in these directories, and of these files, all was said.
    said: HashSet<Id>,
    left_out: u64,
}

impl<'a, 'r> Drive<'a, 'r> {
    pub fn new(img: &'a dyn Tree, report: &'a mut Report<'r>) -> Self {
        Drive {
            img,
            report,
            files: HashMap::new(),
            opened: 0,
            folders: HashMap::new(),
            names: 0,
            pieces: VecDeque::new(),
            said: HashSet::new(),
            left_out: 0,
        }
    }

    /// How many entries it did not show because Windows cannot hold their names, or for
    /// their kind, in the directories that somebody looked at.
    pub fn left_out(&self) -> u64 {
        self.left_out
    }

    pub fn attributes(&mut self, path: &[u16]) -> Answer<u32> {
        self.find(path).map(|node| attributes(&node))
    }

    pub fn open(&mut self, path: &[u16]) -> Answer<(u64, FileInfo)> {
        let node = self.find(path)?;
        let info = self.info_of(&node);
        self.opened += 1;
        self.files.insert(self.opened, node);
        Ok((self.opened, info))
    }

    pub fn close(&mut self, file: u64) {
        self.files.remove(&file);
    }

    pub fn info(&self, file: u64) -> Answer<FileInfo> {
        Ok(self.info_of(&*self.node(file)?))
    }

    /// Damaged data is an error, for all that is asked for with it.
    pub fn read(&mut self, file: u64, at: u64, len: u32) -> Answer<Vec<u8>> {
        let node = self.node(file)?;
        if node.is_dir() {
            return Err(Status::INVALID_DEVICE_REQUEST);
        }
        let size = node.entry.inode.bi_size;
        if at >= size {
            return Err(Status::END_OF_FILE);
        }
        if *node.bad.get_or_init(|| self.is_bad(&node)) {
            return Err(Status::IO_ERROR);
        }
        let end = size.min(at.saturating_add(len.into()));
        let mut data = Vec::with_capacity((end - at) as usize);
        let mut from = at;
        while from < end {
            let nth = from / self.img.piece();
            let to = end.min((nth + 1).saturating_mul(self.img.piece()));
            self.read_within(&node, nth, from..to, &mut data)
                .map_err(|why| {
                    self.unread(&node.entry, why);
                    Status::IO_ERROR
                })?;
            from = to;
        }
        Ok(data)
    }

    /// One whose end could not be read ends with an error.
    pub fn list(&mut self, file: u64, after: Option<&[u16]>, room: usize) -> Answer<Page> {
        let dir = self.node(file)?;
        if !dir.is_dir() {
            return Err(Status::NOT_A_DIRECTORY);
        }
        let folder = self.folder(&dir);
        let dots: &[&[u16]] = match dir.entry.path.is_empty() {
            true => &[],
            false => &[&[DOT], &[DOT, DOT]],
        };
        let mut next = match after {
            None => 0,
            Some(after) => match dots.iter().position(|&dot| dot == after) {
                Some(dot) => dot + 1,
                None => dots.len() + folder.names.partition_point(|n| *n.wide <= *after),
            },
        };
        let (mut entries, mut left) = (Vec::new(), room);
        while next < dots.len() + folder.names.len() {
            let (name, node) = match dots.get(next) {
                Some(&dot) => (dot, Ok(dir.clone())),
                None => {
                    let nth = next - dots.len();
                    (&*folder.names[nth].wide, self.leads_to(&dir, &folder, nth))
                }
            };
            next += 1;
            let Ok(node) = node else { continue };
            let Some(rest) = left.checked_sub(entry_size(name.len())) else {
                return match entries.is_empty() {
                    // nothing would mean that the directory ends here
                    true => Err(Status::BUFFER_OVERFLOW),
                    false => Ok(Page {
                        entries,
                        last: false,
                    }),
                };
            };
            left = rest;
            entries.push(winfsp::Entry {
                name: name.to_vec(),
                info: self.info_of(&node),
            });
        }
        if folder.cut && entries.is_empty() {
            return Err(Status::IO_ERROR);
        }
        Ok(Page {
            entries,
            last: !folder.cut,
        })
    }

    fn node(&self, file: u64) -> Answer<Rc<Node>> {
        self.files.get(&file).cloned().ok_or(Status::INVALID_HANDLE)
    }

    fn root(&mut self) -> Answer<Rc<Node>> {
        let inum = SubvolInum::ROOT;
        let inode = self.img.inode(inum);
        let entry = inode.and_then(|inode| {
            Ok(Entry {
                path: Vec::new(),
                inum,
                kind: kind(&inode)?,
                listed: None,
                inode,
            })
        });
        entry.map(node).map_err(|why| {
            self.report.unread_folder("/", why);
            Status::IO_ERROR
        })
    }

    fn find(&mut self, path: &[u16]) -> Answer<Rc<Node>> {
        let path = String::from_utf16(path).map_err(|_| Status::NAME_NOT_FOUND)?;
        let mut names = path.split('\\').filter(|name| !name.is_empty()).peekable();
        let mut at = self.root()?;
        while let Some(name) = names.next() {
            let not_found = match names.peek() {
                Some(_) => Status::PATH_NOT_FOUND,
                None => Status::NAME_NOT_FOUND,
            };
            if !at.is_dir() {
                return Err(Status::PATH_NOT_FOUND);
            }
            let folder = self.folder(&at);
            at = match folder.places.get(&folded(name)) {
                Some(&nth) => self.leads_to(&at, &folder, nth).map_err(|why| match why {
                    Not::Shown => not_found,
                    Not::Readable => Status::IO_ERROR,
                })?,
                None if folder.cut => return Err(Status::IO_ERROR),
                None => return Err(not_found),
            };
        }
        Ok(at)
    }

    fn folder(&mut self, dir: &Node) -> Rc<Folder> {
        let key = id(dir.entry.inum);
        if let Some(folder) = self.folders.get(&key) {
            return folder.clone();
        }
        let (all, read) = self.img.readdir(dir.entry.inum, &dir.entry.inode);
        let mut folder = Folder {
            names: Vec::with_capacity(all.len()),
            places: HashMap::with_capacity(all.len()),
            cut: read.is_err(),
            first: self.said.insert(key),
        };
        if let (Err(why), true) = (read, folder.first) {
            let path = from_root(&dir.entry.path);
            self.report.unread_folder(&path, why);
        }
        // the first of those that count as equal stays, as in an export
        let mut equal: HashMap<String, Vec<u8>> = HashMap::new();
        for name in all {
            // one that Windows can hold is UTF-8
            let text = String::from_utf8_lossy(&name).into_owned();
            let why = problem(&name).or_else(|| {
                let other = equal.get(&folded(&text))?;
                Some(Problem::CaseCollision(other.clone()))
            });
            if let Some(why) = why {
                if folder.first {
                    let why = format_args!("not in the drive: its name {why}");
                    self.leave_out(&join(&dir.entry.path, &name), why);
                }
                continue;
            }
            equal.insert(folded(&text), name.clone());
            folder.names.push(Name {
                name,
                wide: text.encode_utf16().collect(),
                leads_to: OnceCell::new(),
            });
        }
        folder.names.sort_by(|a, b| a.wide.cmp(&b.wide));
        for (nth, name) in folder.names.iter().enumerate() {
            let text = String::from_utf8_lossy(&name.name);
            folder.places.insert(folded(&text), nth);
        }
        let folder = Rc::new(folder);
        self.names += folder.names.len();
        if self.names > MAX_NAMES {
            self.folders.clear();
            self.names = folder.names.len();
        }
        self.folders.insert(key, folder.clone());
        folder
    }

    /// What name @nth of @folder, which is @dir's, leads to.
    fn leads_to(
        &mut self,
        dir: &Node,
        folder: &Folder,
        nth: usize,
    ) -> std::result::Result<Rc<Node>, Not> {
        let name = &folder.names[nth];
        if let Some(known) = name.leads_to.get() {
            return known.clone();
        }
        let path = join(&dir.entry.path, &name.name);
        let found = child(
            self.img,
            dir.file(),
            &name.name,
            path.clone(),
            &mut HashSet::new(),
        )
        .and_then(|entry| {
            let why = match entry.conflict() {
                Some(why) => why,
                // what Windows can count to
                None if i64::try_from(entry.inode.bi_size).is_err() => {
                    format!("a size of {} bytes", entry.inode.bi_size)
                }
                None => return Ok(entry),
            };
            Err(Error::new(Class::Read, format!("damaged: {why}")))
        });
        let result = match found {
            Ok(entry) if matches!(entry.kind, Kind::Dir | Kind::File) => Ok(node(entry)),
            Ok(entry) => {
                if folder.first {
                    let why = format_args!("not in the drive: it is {}", entry.kind.name());
                    self.leave_out(&path, why);
                }
                Err(Not::Shown)
            }
            Err(why) => {
                if folder.first {
                    self.report.unread(&from_root(&path), why);
                }
                Err(Not::Readable)
            }
        };
        name.leads_to.get_or_init(|| result).clone()
    }

    fn leave_out(&mut self, path: &[u8], why: impl std::fmt::Display) {
        self.left_out += 1;
        self.report.unsupported(&from_root(path), why);
    }

    /// Whether @node is damaged though its data may all be read, as holes stand for what was
    /// lost. One of which only the index is damaged is not.
    fn is_bad(&mut self, node: &Node) -> bool {
        let lost = Lost {
            evidence: self.img.evidence(node.file()),
            disk_missing: self.img.disk_missing(),
            ..Lost::default()
        };
        match lost.verdict() {
            None | Some(Verdict::Unverified) => false,
            Some(Verdict::Damaged | Verdict::Unfinished) => {
                self.unread(&node.entry, Error::new(Class::Read, lost.skipped()));
                true
            }
        }
    }

    /// Said once of each file.
    fn unread(&mut self, entry: &Entry, why: Error) {
        if self.said.insert(id(entry.inum)) {
            self.report.unread(&from_root(&entry.path), why);
        }
    }

    /// @range of @node, which is in its piece @nth, to the end of @data.
    fn read_within(
        &mut self,
        node: &Node,
        nth: u64,
        range: std::ops::Range<u64>,
        data: &mut Vec<u8>,
    ) -> Result<()> {
        let start = nth * self.img.piece();
        let file = id(node.entry.inum);
        let known = self.pieces.iter().find(|p| (p.file, p.nth) == (file, nth));
        if let Some(known) = known {
            let known = known.data.clone();
            return cut_out(&known, start, range, data);
        }
        let end = node.entry.inode.bi_size.min(start + self.img.piece());
        let failed = match self.img.read(node.file(), start..end) {
            Ok(all) => {
                let all = Rc::new(all);
                self.pieces.truncate(MAX_PIECES - 1);
                self.pieces.push_front(Piece {
                    file,
                    nth,
                    data: all.clone(),
                });
                return cut_out(&all, start, range, data);
            }
            Err(why) => why,
        };
        // the damage may be elsewhere in the piece
        let Some(mut cuts) = self.img.cuts(node.file(), start..end) else {
            return Err(failed);
        };
        cuts.extend([start, end]);
        let from = cuts.iter().copied().filter(|&c| c <= range.start);
        let to = cuts.iter().copied().filter(|&c| c >= range.end);
        let from = from.max().unwrap_or(start).max(start);
        let to = to.min().unwrap_or(end).min(end);
        let part = self.img.read(node.file(), from..to)?;
        cut_out(&part, from, range, data)
    }

    fn info_of(&self, node: &Node) -> FileInfo {
        let bi = &node.entry.inode;
        let time = |t: u64| {
            let (sec, nsec) = self.img.time(t);
            filetime(sec, nsec)
        };
        let size = if node.is_dir() { 0 } else { bi.bi_size };
        let (subvol, inum) = id(node.entry.inum);
        FileInfo {
            attributes: attributes(node),
            reparse_tag: 0,
            allocation_size: size.div_ceil(SECTOR) * SECTOR,
            file_size: size,
            creation_time: time(bi.bi_otime),
            last_access_time: time(bi.bi_atime),
            last_write_time: time(bi.bi_mtime),
            change_time: time(bi.bi_ctime),
            // snapshots have the same inodes
            index_number: inum ^ u64::from(subvol.wrapping_sub(1)).rotate_right(16),
            hard_links: 0,
            ea_size: 0,
        }
    }
}

const DOT: u16 = b'.' as u16;

fn node(entry: Entry) -> Rc<Node> {
    let bad = OnceCell::new();
    Rc::new(Node { entry, bad })
}

fn attributes(node: &Node) -> u32 {
    match node.is_dir() {
        true => ATTRIBUTE_DIRECTORY,
        false => ATTRIBUTE_NORMAL,
    }
}

/// @path, whose names are from the root, for a message.
fn from_root(path: &[u8]) -> String {
    format!("/{}", escape(path))
}

/// @range of @data, which starts at @start, to the end of @to.
fn cut_out(data: &[u8], start: u64, range: std::ops::Range<u64>, to: &mut Vec<u8>) -> Result<()> {
    let within = (range.start - start) as usize..(range.end - start) as usize;
    let part = data
        .get(within)
        .ok_or_else(|| Error::new(Class::Read, "a read gave less than the file has"))?;
    to.extend_from_slice(part);
    Ok(())
}

/// A time of Unix as Windows counts: in 100 ns from the year 1601. It knows none before.
fn filetime(sec: i64, nsec: u32) -> u64 {
    const FROM_1601: i64 = 11_644_473_600;
    let ticks = sec
        .saturating_add(FROM_1601)
        .saturating_mul(10_000_000)
        .saturating_add((nsec / 100).into());
    u64::try_from(ticks).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_tree::{PIECE, TestTree};

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// What @asks gets of @img, and what was said.
    fn drive<T>(img: &TestTree, asks: impl FnOnce(&mut Drive<'_, '_>) -> T) -> (T, String) {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        let got = asks(&mut Drive::new(img, &mut report));
        (got, String::from_utf8(err).unwrap())
    }

    fn opened(d: &mut Drive<'_, '_>, path: &str) -> u64 {
        d.open(&wide(path)).unwrap().0
    }

    /// All names of directory @path, asked for with room for @units of a name at a time, or
    /// the error at the end.
    fn names(d: &mut Drive<'_, '_>, path: &str, room: usize) -> (Vec<String>, Answer<()>) {
        let dir = opened(d, path);
        let mut all: Vec<Vec<u16>> = Vec::new();
        let end = loop {
            match d.list(dir, all.last().map(Vec::as_slice), room) {
                Err(why) => break Err(why),
                Ok(page) => {
                    all.extend(page.entries.into_iter().map(|e| e.name));
                    if page.last {
                        break Ok(());
                    }
                }
            }
        };
        let all = all.iter().map(|n| String::from_utf16(n).unwrap());
        (all.collect(), end)
    }

    #[test]
    fn a_directory_is_listed_whole_whatever_room_there_is() {
        let img = TestTree::new()
            .dir("d")
            .file("d/b", b"1")
            .file("d/!", b"1")
            .file("d/a", b"1")
            .dir("d/é");
        for room in [entry_size(2), 300, 4096] {
            let ((sub, root), _) = drive(&img, |d| (names(d, "\\d", room), names(d, "\\", room)));
            let all = [".", "..", "!", "a", "b", "é"].map(String::from).to_vec();
            assert_eq!(sub, (all, Ok(())), "{room}");
            assert_eq!(root, (vec!["d".into()], Ok(())));
        }
        let (got, _) = drive(&img, |d| names(d, "\\d", 8));
        assert_eq!(got, (vec![], Err(Status::BUFFER_OVERFLOW)));
    }

    #[test]
    fn a_name_that_windows_cannot_hold_is_left_out_and_counted_once() {
        let img = TestTree::new()
            .file("README", b"1")
            .file("Readme", b"22")
            .file("a:b", b"1")
            .file("aux.c", b"1")
            .symlink("link", "README")
            .file("z", b"1");
        let ((), said) = drive(&img, |d| {
            for _ in 0..2 {
                assert_eq!(names(d, "", 4096).0, ["README", "z"]);
            }
            assert_eq!(d.left_out(), 4);
            // whatever its case, the one that is shown
            for path in ["\\readme", "\\Readme", "\\README"] {
                assert_eq!(d.open(&wide(path)).unwrap().1.file_size, 1);
            }
            assert_eq!(d.attributes(&wide("\\link")), Err(Status::NAME_NOT_FOUND));
        });
        assert_eq!(said.lines().count(), 4, "{said}");
        assert!(said.contains(": /Readme: not in the drive: its name differs only in case from"));
        assert!(said.contains(": /link: not in the drive: it is a symlink\n"));
    }

    #[test]
    fn a_path_leads_to_its_file_or_says_what_is_missing() {
        let img = TestTree::new()
            .dir("D")
            .file("D/f", b"123")
            .no_inode("gone");
        let ((), _) = drive(&img, |d| {
            assert_eq!(d.attributes(&wide("\\")), Ok(ATTRIBUTE_DIRECTORY));
            assert_eq!(d.attributes(&wide("\\d")), Ok(ATTRIBUTE_DIRECTORY));
            assert_eq!(d.attributes(&wide("\\d\\F")), Ok(ATTRIBUTE_NORMAL));
            for (path, why) in [
                ("\\x", Status::NAME_NOT_FOUND),
                ("\\x\\y", Status::PATH_NOT_FOUND),
                ("\\D\\f\\y", Status::PATH_NOT_FOUND),
                ("\\gone", Status::IO_ERROR),
            ] {
                assert_eq!(d.attributes(&wide(path)), Err(why), "{path}");
            }
            assert_eq!(d.attributes(&[0xd800]), Err(Status::NAME_NOT_FOUND));
        });
    }

    #[test]
    fn a_file_is_read_at_any_place() {
        let data: Vec<u8> = (0..3 * PIECE + 100).map(|i| (i % 251) as u8).collect();
        let img = TestTree::new().file("f", &data);
        let ((), _) = drive(&img, |d| {
            let f = opened(d, "\\f");
            for (at, len) in [(0, 10), (PIECE - 1, 2), (5, 2 * PIECE), (3 * PIECE, 9999)] {
                let want = &data[at..data.len().min(at + len)];
                assert!(d.read(f, at as u64, len as u32).unwrap() == want, "{at}");
            }
            for at in [data.len() as u64, u64::MAX] {
                assert_eq!(d.read(f, at, 1), Err(Status::END_OF_FILE));
            }
            d.close(f);
            assert_eq!(d.read(f, 0, 1), Err(Status::INVALID_HANDLE));
            let root = opened(d, "\\");
            assert_eq!(d.read(root, 0, 1), Err(Status::INVALID_DEVICE_REQUEST));
            let f = opened(d, "\\f");
            assert_eq!(d.list(f, None, 4096), Err(Status::NOT_A_DIRECTORY));
        });
        assert!(img.reads() <= 5, "a piece is read once: {}", img.reads());
    }

    #[test]
    fn damaged_data_is_an_error_and_never_zeroes() {
        const EXTENT: usize = PIECE / 8;
        let data = vec![7; 2 * PIECE];
        let img = TestTree::new()
            .file_bad("f", &data, EXTENT, &[3])
            .file("holes", &data)
            .doubtful("holes", 512)
            .file("moved", &data)
            .moved("moved")
            .file("index", b"123")
            .unverified("index");
        let ((), said) = drive(&img, |d| {
            let f = opened(d, "\\f");
            let bad = 3 * EXTENT as u64;
            for at in [bad, bad + 511, bad - 1] {
                assert_eq!(d.read(f, at, 2), Err(Status::IO_ERROR), "{at}");
            }
            // beside it all is there
            for at in [0, bad - 2, bad + EXTENT as u64, PIECE as u64] {
                assert_eq!(d.read(f, at, 2), Ok(vec![7; 2]), "{at}");
            }
            for path in ["\\holes", "\\moved"] {
                let f = opened(d, path);
                assert_eq!(d.read(f, 0, 1), Err(Status::IO_ERROR), "{path}");
            }
            let f = opened(d, "\\index");
            assert_eq!(d.read(f, 0, 9), Ok(b"123".to_vec()));
        });
        assert_eq!(said.matches("bcw: not read: ").count(), 3, "{said}");
    }

    #[test]
    fn a_directory_that_could_not_be_read_whole_does_not_look_whole() {
        let img = TestTree::new().dir("d").file("d/a", b"1").cut_dir("d");
        let ((), said) = drive(&img, |d| {
            let all = [".", "..", "a"].map(String::from).to_vec();
            assert_eq!(names(d, "\\d", 4096), (all, Err(Status::IO_ERROR)));
            assert_eq!(d.attributes(&wide("\\d\\a")), Ok(ATTRIBUTE_NORMAL));
            assert_eq!(d.attributes(&wide("\\d\\b")), Err(Status::IO_ERROR));
        });
        assert_eq!(said.lines().count(), 1, "{said}");
    }

    #[test]
    fn a_size_that_windows_cannot_count_is_damage() {
        let img = TestTree::new().file_of("f", u64::MAX).file_of("g", 1 << 62);
        let ((), said) = drive(&img, |d| {
            assert_eq!(names(d, "\\", 4096).0, ["g"]);
            let g = opened(d, "\\g");
            assert_eq!(d.info(g).unwrap().file_size, 1 << 62);
        });
        assert!(said.contains("/f: damaged: a size of 18446744073709551615 bytes"));
    }

    #[test]
    fn a_loop_of_directories_is_followed_only_as_far_as_asked() {
        let img = TestTree::new().dir("d").loop_to("d/top", "");
        let ((), _) = drive(&img, |d| {
            let path = "\\d\\top".repeat(100);
            assert_eq!(d.attributes(&wide(&path)), Ok(ATTRIBUTE_DIRECTORY));
        });
    }

    #[test]
    fn times_are_those_of_windows() {
        assert_eq!(filetime(0, 0), 116_444_736_000_000_000);
        assert_eq!(filetime(1, 199), 116_444_736_010_000_001);
        assert_eq!(filetime(-11_644_473_600, 0), 0);
        assert_eq!(filetime(i64::MIN, 0), 0);
        assert_eq!(filetime(i64::MAX, 0), i64::MAX as u64);
    }
}
