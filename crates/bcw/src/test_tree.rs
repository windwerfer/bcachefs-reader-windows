// SPDX-License-Identifier: GPL-2.0
//! A tree in memory for the tests, with entries that cannot be read, and a
//! target disk of limited size.

use crate::doubt::{Doubt, Evidence};
use crate::out::{Out, create};
use crate::unfinished::MOVED;
use crate::walk::{File as Inode, Target, Tree};
use bcachefs_kernel::posix::inode::InodeUnpacked;
use bcachefs_kernel::posix::mode::umode_t;
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcw_core::error::{Class, Error, Result};
use bcw_core::listing::{Kind, Place};
use std::cell::Cell;
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const DIR: u16 = 0o040_755;
const FILE: u16 = 0o100_644;
const SYMLINK: u16 = 0o120_777;

/// A read gives this much at a time.
pub const PIECE: usize = 4096;

#[derive(Default)]
struct Node {
    mode: u16,
    size: u64,
    data: Vec<u8>,
    /// It is read in extents of this many bytes, of which these cannot be.
    extent: usize,
    bad: Vec<Range<usize>>,
    doubt: Option<u64>,
    /// What leads to it is damaged.
    unverified: bool,
    /// Its data was being moved.
    moved: bool,
    /// Where its extents are cannot be read here.
    blind: Range<usize>,
    /// Without extents.
    hole: Range<usize>,
    entries: Vec<(Vec<u8>, u64)>,
    doubtful_names: bool,
    /// What its directory says it is, if not what it is.
    listed: Option<Kind>,
    /// Reading a symlink's target fails, or a directory after its entries.
    fails: bool,
    /// The names it has besides its first.
    more_links: u32,
}

/// Every node by its inode number.
pub struct TestTree {
    nodes: HashMap<u64, Node>,
    next: u64,
    /// The live subvolumes, and where each is.
    subvolumes: Vec<(SubvolInum, Place)>,
    disk_missing: bool,
    reads: Cell<u64>,
    /// What cuts() says, if not the truth.
    cuts: Option<Vec<u64>>,
}

impl TestTree {
    pub fn new() -> Self {
        let root = Node {
            mode: DIR,
            ..Node::default()
        };
        TestTree {
            nodes: HashMap::from([(SubvolInum::ROOT.inum, root)]),
            next: SubvolInum::ROOT.inum + 1,
            subvolumes: vec![(SubvolInum::ROOT, Place::At(b"/".to_vec()))],
            disk_missing: false,
            reads: Cell::new(0),
            cuts: None,
        }
    }

    fn find(&self, path: &str) -> u64 {
        path.split('/')
            .filter(|c| !c.is_empty())
            .fold(SubvolInum::ROOT.inum, |dir, name| {
                let mut entries = self.nodes[&dir].entries.iter();
                entries.find(|e| e.0 == name.as_bytes()).unwrap().1
            })
    }

    /// A dirent at @path, whose directory exists, to inode @inum.
    fn link(&mut self, path: &str, inum: u64) {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let dir = self.find(dir);
        let entries = &mut self.nodes.get_mut(&dir).unwrap().entries;
        entries.push((name.as_bytes().to_vec(), inum));
    }

    fn add(mut self, path: &str, node: Node) -> Self {
        self.link(path, self.next);
        self.nodes.insert(self.next, node);
        self.next += 1;
        self
    }

    pub fn dir(self, path: &str) -> Self {
        let mode = DIR;
        self.add(
            path,
            Node {
                mode,
                ..Node::default()
            },
        )
    }

    pub fn file(self, path: &str, data: &[u8]) -> Self {
        self.file_cut(path, data, data.len())
    }

    /// A file of which only the first @good bytes can be read.
    pub fn file_cut(self, path: &str, data: &[u8], good: usize) -> Self {
        self.file_in(path, data, PIECE, std::iter::once(good..data.len()))
    }

    /// A file in extents of @extent bytes; those numbered @bad cannot be read.
    pub fn file_bad(self, path: &str, data: &[u8], extent: usize, bad: &[usize]) -> Self {
        let bad = bad.iter().map(|b| b * extent..(b + 1) * extent);
        self.file_in(path, data, extent, bad)
    }

    fn file_in(
        self,
        path: &str,
        data: &[u8],
        extent: usize,
        bad: impl Iterator<Item = Range<usize>>,
    ) -> Self {
        let node = Node {
            mode: FILE,
            size: data.len() as u64,
            data: data.to_vec(),
            extent,
            bad: bad.collect(),
            ..Node::default()
        };
        self.add(path, node)
    }

    /// A file whose data and extents cannot be read in @gone.
    pub fn file_blind(mut self, path: &str, data: &[u8], gone: Range<usize>) -> Self {
        self = self.file_in(path, data, PIECE, std::iter::once(gone.clone()));
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().blind = gone;
        self
    }

    /// The extents of @path show that it is damaged, up to @missing bytes gone.
    pub fn doubtful(mut self, path: &str, missing: u64) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().doubt = Some(missing);
        self
    }

    /// The data of @path was being moved when the disk was unplugged.
    pub fn moved(mut self, path: &str) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().moved = true;
        self
    }

    /// What leads to @path is damaged.
    pub fn unverified(mut self, path: &str) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().unverified = true;
        self
    }

    /// Its directory says that @path is @kind.
    pub fn listed_as(mut self, path: &str, kind: Kind) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().listed = Some(kind);
        self
    }

    /// The names in directory @path are in a damaged place.
    pub fn doubtful_dir(mut self, path: &str) -> Self {
        let dir = self.find(path);
        self.nodes.get_mut(&dir).unwrap().doubtful_names = true;
        self
    }

    /// cuts() says @cuts of every file.
    pub fn cut_at(mut self, cuts: &[u64]) -> Self {
        self.cuts = Some(cuts.to_vec());
        self
    }

    /// How many reads of files there were.
    pub fn reads(&self) -> u64 {
        self.reads.get()
    }

    /// A file whose inode says @size, without data.
    pub fn file_of(self, path: &str, size: u64) -> Self {
        let node = Node {
            mode: FILE,
            size,
            ..Node::default()
        };
        self.add(path, node)
    }

    /// The file at @path has no data in @hole.
    pub fn hole(mut self, path: &str, hole: Range<usize>) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().hole = hole;
        self
    }

    /// The inode of the file at @path says that it has @size bytes.
    pub fn size_is(mut self, path: &str, size: u64) -> Self {
        let file = self.find(path);
        self.nodes.get_mut(&file).unwrap().size = size;
        self
    }

    /// The directory at @path is the root of a subvolume of its own.
    pub fn subvolume(mut self, path: &str) -> Self {
        let inum = self.find(path);
        self.add_subvolume(inum, Place::At(format!("/{path}").into_bytes()));
        self
    }

    /// A subvolume that no entry leads to, though it may say that it is at @place.
    pub fn unreached(mut self, place: Place) -> Self {
        self.next += 1;
        self.add_subvolume(self.next - 1, place);
        self
    }

    fn add_subvolume(&mut self, inum: u64, place: Place) {
        let subvol = self.subvolumes.len() as u32 + 1;
        self.subvolumes.push((SubvolInum { subvol, inum }, place));
    }

    /// Not all its disks were given.
    pub fn without_a_disk(mut self) -> Self {
        self.disk_missing = true;
        self
    }

    /// A symlink to @target.
    pub fn symlink(self, path: &str, target: &str) -> Self {
        let node = Node {
            mode: SYMLINK,
            size: target.len() as u64,
            data: target.into(),
            ..Node::default()
        };
        self.add(path, node)
    }

    /// A symlink whose target cannot be read.
    pub fn bad_symlink(mut self, path: &str) -> Self {
        self = self.symlink(path, "there");
        let link = self.find(path);
        self.nodes.get_mut(&link).unwrap().fails = true;
        self
    }

    /// Reading directory @path fails after the entries it has.
    pub fn cut_dir(mut self, path: &str) -> Self {
        let dir = self.find(path);
        self.nodes.get_mut(&dir).unwrap().fails = true;
        self
    }

    /// A dirent whose inode is gone.
    pub fn no_inode(mut self, path: &str) -> Self {
        self.link(path, self.next);
        self.next += 1;
        self
    }

    /// The file at @to gets the name @path too.
    pub fn hard_link(mut self, path: &str, to: &str) -> Self {
        let file = self.find(to);
        self.link(path, file);
        self.nodes.get_mut(&file).unwrap().more_links += 1;
        self
    }

    /// A dirent at @path to the directory at @to.
    pub fn loop_to(mut self, path: &str, to: &str) -> Self {
        self.link(path, self.find(to));
        self
    }

    fn node(&self, inum: SubvolInum) -> Result<&Node> {
        self.nodes
            .get(&inum.inum)
            .ok_or_else(|| Error::new(Class::Read, format!("inode 1:{}: ENOENT", inum.inum)))
    }
}

fn unless(fails: bool, what: &str) -> Result<()> {
    match fails {
        true => Err(Error::new(Class::Read, format!("{what}: EIO"))),
        false => Ok(()),
    }
}

impl Tree for TestTree {
    fn inode(&self, inum: SubvolInum) -> Result<InodeUnpacked> {
        let node = self.node(inum)?;
        Ok(InodeUnpacked {
            bi_mode: umode_t(node.mode),
            bi_size: node.size,
            bi_nlink: node.more_links,
            ..InodeUnpacked::default()
        })
    }

    fn lookup(&self, dir: SubvolInum, _: &InodeUnpacked, name: &[u8]) -> Result<Option<Target>> {
        let mut entries = self.node(dir)?.entries.iter();
        let kind = |n: &Node| n.listed.or(Kind::from_mode(n.mode.into()));
        Ok(entries.find(|e| e.0 == name).map(|&(_, inum)| {
            let root = self.subvolumes.iter().find(|s| s.0.inum == inum);
            let subvol = root.map_or(dir.subvol, |s| s.0.subvol);
            (
                SubvolInum { subvol, inum },
                self.nodes.get(&inum).and_then(kind),
            )
        }))
    }

    fn readdir(&self, dir: SubvolInum, _: &InodeUnpacked) -> (Vec<Vec<u8>>, Result<()>) {
        let node = &self.nodes[&dir.inum];
        let mut entries: Vec<_> = node.entries.iter().map(|e| e.0.clone()).collect();
        entries.sort();
        (entries, unless(node.fails, "reading a directory"))
    }

    fn piece(&self) -> u64 {
        PIECE as u64
    }

    fn live(&self) -> Result<Vec<SubvolInum>> {
        Ok(self.subvolumes.iter().map(|s| s.0).collect())
    }

    fn places(&self, roots: &[SubvolInum], each: &mut dyn FnMut(SubvolInum, Place)) {
        let of = |r: &&(SubvolInum, Place)| roots.contains(&r.0);
        let places = self.subvolumes.iter().filter(of);
        places.for_each(|(root, place)| each(*root, place.clone()));
    }

    fn details(&self) -> Option<String> {
        None
    }

    fn disk_missing(&self) -> bool {
        self.disk_missing
    }

    fn read(&self, file: Inode<'_>, range: Range<u64>) -> Result<Vec<u8>> {
        self.reads.set(self.reads.get() + 1);
        let node = self.node(file.0)?;
        let range = range.start as usize..range.end as usize;
        let meets = |b: &Range<usize>| !b.is_empty() && b.start < range.end && range.start < b.end;
        unless(node.bad.iter().any(meets), "reading file data")?;
        // past its data it is a hole
        let there = node.data.iter().skip(range.start).copied();
        let zeroes = std::iter::repeat(0);
        Ok(there.chain(zeroes).take(range.len()).collect())
    }

    fn cuts(&self, file: Inode<'_>, range: Range<u64>) -> Option<Vec<u64>> {
        let node = &self.nodes[&file.0.inum];
        let blind = node.blind.start as u64..node.blind.end as u64;
        if range.start < blind.end && blind.start < range.end {
            return None;
        }
        let all = || (0..range.end).step_by(node.extent);
        Some(self.cuts.clone().unwrap_or_else(|| all().collect()))
    }

    fn data_from(&self, file: Inode<'_>, from: u64) -> Option<u64> {
        let node = &self.nodes[&file.0.inum];
        let hole = node.hole.start as u64..node.hole.end as u64;
        let from = if hole.contains(&from) { hole.end } else { from };
        (from < node.data.len() as u64).then_some(from)
    }

    fn blind_to(&self, file: Inode<'_>, from: u64) -> Option<u64> {
        let node = &self.nodes[&file.0.inum];
        let blind = node.blind.start as u64..node.blind.end as u64;
        blind.contains(&from).then_some(blind.end)
    }

    fn evidence(&self, file: Inode<'_>) -> Evidence {
        let node = &self.nodes[&file.0.inum];
        Evidence {
            damage: node.doubt.map(|missing| Doubt {
                why: "its extents are wrong".into(),
                missing,
            }),
            index: node.unverified.then(|| "inodes".into()),
            unfinished: node.moved.then_some(MOVED),
        }
    }

    fn doubtful_names(&self, dir: SubvolInum) -> bool {
        self.nodes[&dir.inum].doubtful_names
    }

    fn readlink(&self, inum: SubvolInum, _: &InodeUnpacked) -> Result<Vec<u8>> {
        let node = self.node(inum)?;
        unless(node.fails, "reading file data").map(|()| node.data.clone())
    }

    fn time(&self, _: u64) -> (i64, u32) {
        (1, 0)
    }
}

/// A file on a disk with @room bytes left, and what a write past them meets.
struct Limited {
    out: Box<dyn Out>,
    room: Rc<Cell<usize>>,
    full: io::ErrorKind,
}

impl Out for Limited {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        let left = self.room.get().checked_sub(data.len());
        self.room.set(left.ok_or(self.full)?);
        self.out.write(data)
    }

    fn skip(&mut self, len: u64) {
        self.out.skip(len);
    }

    fn finish(self: Box<Self>) -> io::Result<File> {
        self.out.finish()
    }
}

/// create() on a disk with @room bytes left, and @full past them.
pub fn disk_with(room: usize, full: io::ErrorKind) -> impl Fn(&Path) -> io::Result<Box<dyn Out>> {
    let room = Rc::new(Cell::new(room));
    move |path| {
        let out = create(path)?;
        let room = room.clone();
        Ok(Box::new(Limited { out, room, full }))
    }
}

/// A new path for an export of the test @name, removed at the end.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("bcw-export-{}-{name}", std::process::id()));
        assert!(!dir.exists(), "{}", dir.display());
        Scratch(dir)
    }

    /// Every file and directory in it, a directory with a `/`, in order.
    pub fn holds(&self) -> Vec<String> {
        fn into(dir: &Path, at: &str, found: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten() {
                let e = e.unwrap();
                let path = format!("{at}{}", e.file_name().to_str().unwrap());
                if e.path().is_dir() {
                    found.push(format!("{path}/"));
                    into(&e.path(), &format!("{path}/"), found);
                } else {
                    found.push(path);
                }
            }
        }
        let mut found = Vec::new();
        into(&self.0, "", &mut found);
        found.sort();
        found
    }

    pub fn read(&self, path: &str) -> Vec<u8> {
        std::fs::read(self.0.join(path)).unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
