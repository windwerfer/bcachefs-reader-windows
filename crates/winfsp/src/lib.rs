// SPDX-License-Identifier: GPL-2.0
//! A read-only drive by WinFsp, "Windows File System Proxy, Copyright (C) Bill
//! Zissimopoulos", <https://github.com/winfsp/winfsp>, which has to be installed. Its DLL is
//! loaded while running; the declarations are our own (docs/winfsp-licence.md). Who gives
//! the answers is behind [`Answers`]: this crate knows no filesystem.

// off Windows only the tests use all of it
#[cfg_attr(not(windows), allow(dead_code))]
mod layout;
#[cfg(windows)]
mod load;
#[cfg(windows)]
pub mod process;
#[cfg(windows)]
pub mod sparse;
#[cfg(all(windows, feature = "stand-in"))]
pub mod stand_in;
#[cfg(windows)]
mod volume;

pub use layout::{ATTRIBUTE_DIRECTORY, ATTRIBUTE_NORMAL, FileInfo, Status, entry_size};
#[cfg(windows)]
pub use load::Error;
#[cfg(windows)]
pub use volume::Volume;

/// An entry of a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// At most 255 units.
    pub name: Vec<u16>,
    pub info: FileInfo,
}

/// Some entries of a directory, in its order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub entries: Vec<Entry>,
    /// Nothing comes after them.
    pub last: bool,
}

/// What a drive is asked. The questions come from several threads. A path is from the root,
/// with `\` between and before the names; a file is what open() gave.
pub trait Answers: Send + Sync {
    /// The attributes of what is at @path.
    fn attributes(&self, path: &[u16]) -> Result<u32, Status>;

    fn open(&self, path: &[u16]) -> Result<(u64, FileInfo), Status>;

    fn close(&self, file: u64);

    fn info(&self, file: u64) -> Result<FileInfo, Status>;

    /// At most @len bytes from @at; fewer only at the end of the file.
    fn read(&self, file: u64, at: u64, len: u32) -> Result<Vec<u8>, Status>;

    /// The entries of directory @file after the one called @after, or from the first: as
    /// many as take @room bytes, by entry_size().
    fn list(&self, file: u64, after: Option<&[u16]>, room: usize) -> Result<Page, Status>;

    /// The drive has ended, and not because its Volume was dropped.
    fn stopped(&self);
}
