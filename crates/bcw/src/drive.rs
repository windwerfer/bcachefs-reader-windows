// SPDX-License-Identifier: GPL-2.0
//! The tree of an image as Windows asks for it: by paths that ignore case, in pages of a
//! directory and at any place of a file. It is asked one question after the other, and knows
//! nothing of who asks: serve.rs passes the questions on.

use crate::doubt::Verdict;
use crate::folders::{Folder, Folders, Node, Not, id};
use crate::kept::names;
use crate::lost::Lost;
use crate::messages::{Id, Note, What};
use crate::walk::{Entry, File, Tree, child, kind};
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcw_core::error::{Class, Error, Result};
use bcw_core::listing::{Kind, join};
use bcw_core::names::escape;
use bcw_core::winname::folded;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Display;
use std::rc::Rc;
use winfsp::{ATTRIBUTE_DIRECTORY, ATTRIBUTE_NORMAL, FileInfo, Page, Status, entry_size};

type Answer<T> = std::result::Result<T, Status>;

/// The most pieces of files that are kept in memory.
const MAX_PIECES: usize = 8;

/// What a file takes on a disk with such sectors, for Windows to show.
const SECTOR: u64 = 4096;

/// The largest file that Windows can count, in whole sectors.
const MAX_SIZE: u64 = i64::MAX as u64 / SECTOR * SECTOR;

/// Index numbers from here on are handed out; below are the inode numbers of the main
/// subvolume, all of them but a damaged one's.
pub const HANDED_OUT: u64 = 1 << 63;

impl Node {
    fn file(&self) -> File<'_> {
        (self.entry.inum, &self.entry.inode)
    }

    fn is_dir(&self) -> bool {
        self.entry.kind == Kind::Dir
    }
}

/// A piece of a file, as it was read.
struct Piece {
    file: Id,
    nth: u64,
    data: Rc<Vec<u8>>,
}

pub struct Drive<'a> {
    img: &'a dyn Tree,
    note: &'a mut dyn FnMut(Note),
    files: HashMap<u64, Rc<Node>>,
    opened: u64,
    folders: Folders,
    pieces: VecDeque<Piece>,
    /// Of these files, and of the names in these directories, all was said.
    said: HashSet<Id>,
    /// What was said of what a name leads to, by its directory: that may be read again.
    said_of: HashSet<(Id, Vec<u8>)>,
    /// The index numbers that were handed out.
    indexes: HashMap<Id, u64>,
    /// An engine has crashed at these paths.
    refused: Vec<Vec<String>>,
}

impl<'a> Drive<'a> {
    /// What the user is to hear goes to @note, once.
    pub fn new(img: &'a dyn Tree, note: &'a mut dyn FnMut(Note)) -> Self {
        Drive {
            img,
            note,
            files: HashMap::new(),
            opened: 0,
            folders: Folders::new(),
            pieces: VecDeque::new(),
            said: HashSet::new(),
            said_of: HashSet::new(),
            indexes: HashMap::new(),
            refused: Vec::new(),
        }
    }

    /// What is at @path is not looked at, and shown as if it were damaged. To be told before
    /// anything is asked, as what is known already stays.
    pub fn refuse(&mut self, path: &[u16]) {
        self.refused.push(names(path));
    }

    /// Whether @path of the image is one of those.
    fn is_refused(&self, path: &[u8]) -> bool {
        // mostly there are none
        !self.refused.is_empty() && {
            let path = String::from_utf8_lossy(path);
            let path: Vec<_> = path.split('/').map(folded).collect();
            self.refused.contains(&path)
        }
    }

    /// The path of @file, from the root, for a message.
    #[cfg(debug_assertions)]
    pub fn path(&self, file: u64) -> String {
        let node = self.files.get(&file);
        node.map_or(String::new(), |node| from_root(&node.entry.path))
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

    pub fn info(&mut self, file: u64) -> Answer<FileInfo> {
        let node = self.node(file)?;
        Ok(self.info_of(&node))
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

    /// One whose end could not be read ends with an error. An entry that is damaged is there,
    /// and it is an error to open it: so a copy does not end as if all were in it.
    pub fn list(&mut self, file: u64, after: Option<&[u16]>, room: usize) -> Answer<Page> {
        let dir = self.node(file)?;
        if !dir.is_dir() {
            return Err(Status::NOT_A_DIRECTORY);
        }
        self.folders.next_question();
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
            let (name, info) = match dots.get(next) {
                Some(&dot) => (dot, self.info_of(&dir)),
                None => {
                    let nth = next - dots.len();
                    let info = match self.leads_to(&dir, &folder, nth) {
                        Ok(node) => self.info_of(&node),
                        Err(Not::Readable { dir }) => unreadable(dir),
                        Err(Not::Shown) => {
                            next += 1;
                            continue;
                        }
                    };
                    (&*folder.names[nth].wide, info)
                }
            };
            next += 1;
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
                info,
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
            self.say(What::UnreadFolder, (id(inum), None), &[], &why);
            Status::IO_ERROR
        })
    }

    fn find(&mut self, path: &[u16]) -> Answer<Rc<Node>> {
        let path = String::from_utf16(path).map_err(|_| Status::NAME_NOT_FOUND)?;
        let mut names = path.split('\\').filter(|name| !name.is_empty()).peekable();
        self.folders.next_question();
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
            at = match folder.place(name) {
                Some(nth) => self.leads_to(&at, &folder, nth).map_err(|why| match why {
                    Not::Shown => not_found,
                    Not::Readable { .. } => Status::IO_ERROR,
                })?,
                None if folder.cut => return Err(Status::IO_ERROR),
                None => return Err(not_found),
            };
        }
        Ok(at)
    }

    fn folder(&mut self, dir: &Node) -> Rc<Folder> {
        let key = id(dir.entry.inum);
        if let Some(folder) = self.folders.get(key) {
            return folder;
        }
        let (all, read) = self.img.readdir(dir.entry.inum, &dir.entry.inode);
        let (cut, first) = (read.is_err(), self.said.insert(key));
        if let (Err(why), true) = (read, first) {
            self.say(What::UnreadFolder, (key, None), &dir.entry.path, &why);
        }
        let folder = Folder::new(all, cut, &mut |name, why| {
            if first {
                let why = format_args!("not in the drive: its name {why}");
                let of = (key, Some(name.to_vec()));
                self.say(What::LeftOut, of, &join(&dir.entry.path, name), &why);
            }
        });
        self.folders.add(key, folder)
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
        if self.is_refused(&path) {
            let bad = Err(self.not_readable(dir, &name.name));
            return name.leads_to.get_or_init(|| bad).clone();
        }
        let of = (id(dir.entry.inum), Some(name.name.clone()));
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
                None if entry.inode.bi_size > MAX_SIZE => {
                    format!("a size of {} bytes", entry.inode.bi_size)
                }
                None => return Ok(entry),
            };
            Err(Error::new(Class::Read, format!("damaged: {why}")))
        });
        let result = match found {
            Ok(entry) if matches!(entry.kind, Kind::Dir | Kind::File) => Ok(node(entry)),
            Ok(entry) => {
                if self.first_of(dir, &name.name) {
                    let why = format_args!("not in the drive: it is {}", entry.kind.name());
                    self.say(What::LeftOut, of, &path, &why);
                }
                Err(Not::Shown)
            }
            Err(why) => {
                if self.first_of(dir, &name.name) {
                    self.say(What::Unread, of, &path, &why);
                }
                Err(self.not_readable(dir, &name.name))
            }
        };
        name.leads_to.get_or_init(|| result).clone()
    }

    /// That @name in @dir leads to nothing that can be read.
    fn not_readable(&self, dir: &Node, name: &[u8]) -> Not {
        let (inum, inode) = dir.file();
        let listed = self.img.lookup(inum, inode, name);
        let dir = matches!(listed, Ok(Some((_, Some(Kind::Dir)))));
        Not::Readable { dir }
    }

    /// Whether nothing was said yet of what @name in @dir leads to.
    fn first_of(&mut self, dir: &Node, name: &[u8]) -> bool {
        self.said_of.insert((id(dir.entry.inum), name.to_vec()))
    }

    fn say(&mut self, what: What, of: (Id, Option<Vec<u8>>), path: &[u8], why: &dyn Display) {
        (self.note)(Note {
            what,
            of,
            path: from_root(path),
            why: why.to_string(),
        });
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
        let of = id(entry.inum);
        if self.said.insert(of) {
            self.say(What::Unread, (of, None), &entry.path, &why);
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

    fn info_of(&mut self, node: &Node) -> FileInfo {
        let bi = &node.entry.inode;
        let time = |t: u64| {
            let (sec, nsec) = self.img.time(t);
            filetime(sec, nsec)
        };
        let size = if node.is_dir() { 0 } else { bi.bi_size };
        FileInfo {
            attributes: attributes(node),
            reparse_tag: 0,
            allocation_size: size.next_multiple_of(SECTOR),
            file_size: size,
            creation_time: time(bi.bi_otime),
            last_access_time: time(bi.bi_atime),
            last_write_time: time(bi.bi_mtime),
            change_time: time(bi.bi_ctime),
            index_number: self.index(id(node.entry.inum)),
            hard_links: 0,
            ea_size: 0,
        }
    }

    /// Another number for each file. Those of a snapshot have the inode numbers of the
    /// files they were made from, so they are handed one, which another mount may change.
    fn index(&mut self, file: Id) -> u64 {
        if file.0 == SubvolInum::ROOT.subvol && file.1 < HANDED_OUT {
            return file.1;
        }
        let next = HANDED_OUT + self.indexes.len() as u64;
        *self.indexes.entry(file).or_insert(next)
    }
}

const DOT: u16 = b'.' as u16;

fn node(entry: Entry) -> Rc<Node> {
    let bad = OnceCell::new();
    Rc::new(Node { entry, bad })
}

fn attributes(node: &Node) -> u32 {
    kind_of(node.is_dir())
}

fn kind_of(dir: bool) -> u32 {
    match dir {
        true => ATTRIBUTE_DIRECTORY,
        false => ATTRIBUTE_NORMAL,
    }
}

/// What a directory says of an entry of which nothing else is known.
fn unreadable(dir: bool) -> FileInfo {
    FileInfo {
        attributes: kind_of(dir),
        ..FileInfo::default()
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

    /// What @asks gets of @img, and what was said, a line each.
    fn drive<T>(img: &TestTree, asks: impl FnOnce(&mut Drive<'_>) -> T) -> (T, String) {
        let mut said = String::new();
        let mut note = |n: Note| {
            let what = match n.what {
                What::LeftOut => "left out",
                What::Unread | What::UnreadFolder => "not read",
            };
            said += &format!("{what}: {}: {}\n", n.path, n.why);
        };
        let got = asks(&mut Drive::new(img, &mut note));
        (got, said)
    }

    fn opened(d: &mut Drive<'_>, path: &str) -> u64 {
        d.open(&wide(path)).unwrap().0
    }

    /// All names of directory @path, asked for with room for @units of a name at a time, or
    /// the error at the end.
    fn names(d: &mut Drive<'_>, path: &str, room: usize) -> (Vec<String>, Answer<()>) {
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

    fn kind(d: &mut Drive<'_>, path: &[u16]) -> Answer<u32> {
        d.open(path).map(|(_, info)| info.attributes)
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
            // whatever its case, the one that is shown
            for path in ["\\readme", "\\Readme", "\\README"] {
                assert_eq!(d.open(&wide(path)).unwrap().1.file_size, 1);
            }
            assert_eq!(
                d.open(&wide("\\link")).map(drop),
                Err(Status::NAME_NOT_FOUND)
            );
        });
        assert_eq!(said.matches("left out: ").count(), 4, "{said}");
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
            assert_eq!(kind(d, &wide("\\")), Ok(ATTRIBUTE_DIRECTORY));
            assert_eq!(kind(d, &wide("\\d")), Ok(ATTRIBUTE_DIRECTORY));
            assert_eq!(kind(d, &wide("\\d\\F")), Ok(ATTRIBUTE_NORMAL));
            for (path, why) in [
                ("\\x", Status::NAME_NOT_FOUND),
                ("\\x\\y", Status::PATH_NOT_FOUND),
                ("\\D\\f\\y", Status::PATH_NOT_FOUND),
                ("\\gone", Status::IO_ERROR),
            ] {
                assert_eq!(d.open(&wide(path)).map(drop), Err(why), "{path}");
            }
            assert_eq!(d.open(&[0xd800]).map(drop), Err(Status::NAME_NOT_FOUND));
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
        assert_eq!(said.matches("not read: ").count(), 3, "{said}");
    }

    #[test]
    fn a_directory_that_could_not_be_read_whole_does_not_look_whole() {
        let img = TestTree::new().dir("d").file("d/a", b"1").cut_dir("d");
        let ((), said) = drive(&img, |d| {
            let all = [".", "..", "a"].map(String::from).to_vec();
            assert_eq!(names(d, "\\d", 4096), (all, Err(Status::IO_ERROR)));
            assert_eq!(kind(d, &wide("\\d\\a")), Ok(ATTRIBUTE_NORMAL));
            assert_eq!(d.open(&wide("\\d\\b")).map(drop), Err(Status::IO_ERROR));
        });
        assert_eq!(said.lines().count(), 1, "{said}");
    }

    #[test]
    fn a_size_that_windows_cannot_count_is_damage() {
        let img = TestTree::new()
            .file_of("f", u64::MAX)
            .file_of("g", MAX_SIZE)
            .file_of("h", MAX_SIZE + 1);
        let ((), said) = drive(&img, |d| {
            let all = ["f", "g", "h"].map(String::from).to_vec();
            assert_eq!(names(d, "\\", 4096), (all, Ok(())));
            for path in ["\\f", "\\h"] {
                assert_eq!(d.open(&wide(path)), Err(Status::IO_ERROR), "{path}");
            }
            let g = opened(d, "\\g");
            let info = d.info(g).unwrap();
            assert_eq!((info.file_size, info.allocation_size), (MAX_SIZE, MAX_SIZE));
            assert!(i64::try_from(info.allocation_size).is_ok());
        });
        assert!(said.contains("/f: damaged: a size of 18446744073709551615 bytes"));
        assert!(said.contains("/h: damaged: a size of 9223372036854771713 bytes"));
    }

    #[test]
    fn a_damaged_entry_is_listed_and_cannot_be_opened() {
        let img = TestTree::new()
            .file("a", b"1")
            .no_inode("gone")
            .file("kind", b"1")
            .listed_as("kind", Kind::Dir)
            .file("z", b"1");
        let ((), said) = drive(&img, |d| {
            let root = opened(d, "\\");
            let page = d.list(root, None, 4096).unwrap();
            let shown = page
                .entries
                .iter()
                .map(|e| (e.name.len(), e.info.attributes));
            assert_eq!(
                shown.collect::<Vec<_>>(),
                [
                    (1, ATTRIBUTE_NORMAL),
                    (4, ATTRIBUTE_NORMAL),
                    (4, ATTRIBUTE_DIRECTORY),
                    (1, ATTRIBUTE_NORMAL)
                ]
            );
            for path in ["\\gone", "\\kind", "\\kind\\x"] {
                assert_eq!(
                    d.open(&wide(path)).map(drop),
                    Err(Status::IO_ERROR),
                    "{path}"
                );
                assert_eq!(d.open(&wide(path)), Err(Status::IO_ERROR), "{path}");
            }
        });
        assert_eq!(said.matches("not read: ").count(), 2, "{said}");
        assert_eq!(said.lines().count(), 2, "{said}");
    }

    #[test]
    fn what_is_refused_is_listed_and_not_looked_at() {
        // that it has no inode would be said if anybody looked
        let img = TestTree::new()
            .dir("D")
            .no_inode("D/\u{c4}")
            .file("D/b", b"1")
            .dir("s")
            .file("s/x", b"1");
        let ((), said) = drive(&img, |d| {
            d.refuse(&wide("\\d\\\u{e4}"));
            d.refuse(&wide("\\S"));
            assert_eq!(names(d, "\\D", 4096).0, [".", "..", "b", "\u{c4}"]);
            let root = opened(d, "\\");
            let page = d.list(root, None, 4096).unwrap();
            let shown = page.entries.iter().map(|e| e.info.attributes);
            assert_eq!(shown.collect::<Vec<_>>(), [ATTRIBUTE_DIRECTORY; 2]);
            for path in ["\\d\\\u{c4}", "\\s", "\\s\\x"] {
                assert_eq!(kind(d, &wide(path)), Err(Status::IO_ERROR), "{path}");
            }
            assert_eq!(kind(d, &wide("\\d\\b")), Ok(ATTRIBUTE_NORMAL));
        });
        assert_eq!(said, "");
    }

    #[test]
    fn what_nobody_had_looked_at_is_said_when_a_directory_is_read_again() {
        let img = TestTree::new()
            .dir("d")
            .file("d/a", b"1")
            .file("d/a:b", b"1")
            .symlink("d/link", "a")
            .symlink("d/other", "a")
            .no_inode("d/gone")
            .dir("e")
            .file("e/f", b"1");
        let ((), said) = drive(&img, |d| {
            d.folders = Folders::of(1);
            // in turn, so that each drives out the other
            for path in ["\\d\\a", "\\e\\f", "\\d\\link", "\\e\\f", "\\d\\link"] {
                let _ = d.open(&wide(path));
            }
            for _ in 0..2 {
                assert_eq!(names(d, "\\d", 4096).0, [".", "..", "a", "gone"]);
                assert_eq!(names(d, "\\e", 4096).0, [".", "..", "f"]);
            }
        });
        assert_eq!(said.matches("left out: ").count(), 3, "{said}");
        assert_eq!(said.lines().count(), 4, "{said}");
    }

    #[test]
    fn two_paths_have_one_index_number_only_if_they_are_one_file() {
        // the subvolume has the inode numbers of the main one, as a snapshot does
        let img = TestTree::new()
            .file("f", b"1")
            .hard_link("g", "f")
            .dir("s")
            .subvolume("s")
            .hard_link("s/f", "f")
            .hard_link("s/g", "f");
        let (numbers, _) = drive(&img, |d| {
            ["\\f", "\\g", "\\s\\f", "\\s\\g", "\\s"]
                .map(|path| d.open(&wide(path)).unwrap().1.index_number)
        });
        let [f, g, sf, sg, s] = numbers;
        assert_eq!((f, sf), (g, sg));
        assert_eq!(HashSet::from([f, sf, s]).len(), 3, "{numbers:?}");
        assert!(!numbers.contains(&0));
    }

    #[test]
    fn a_loop_of_directories_is_followed_only_as_far_as_asked() {
        let img = TestTree::new().dir("d").loop_to("d/top", "");
        let ((), _) = drive(&img, |d| {
            let path = "\\d\\top".repeat(100);
            assert_eq!(kind(d, &wide(&path)), Ok(ATTRIBUTE_DIRECTORY));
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
