// SPDX-License-Identifier: GPL-2.0
//! A file written sparse: a block of zeroes is skipped over instead of
//! written, and the length is set at the end, so a hole in the image stays a
//! hole where the host filesystem has them.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};

/// The unit a run of zeroes is skipped in: the page and the usual cluster.
pub const BLOCK: usize = 4096;

pub struct SparseFile {
    file: File,
    len: u64,
    /// Up to where the host has it: what is between that and len is zeroes.
    there: u64,
    /// Called before the first hole is made by skip().
    prepare: Option<fn(&File)>,
}

impl SparseFile {
    /// @prepare tells the host that @file will have holes, where that has to be said.
    pub fn new(file: File, prepare: fn(&File)) -> Self {
        SparseFile {
            file,
            len: 0,
            there: 0,
            prepare: Some(prepare),
        }
    }

    /// @data at the end of what was written so far.
    pub fn write(&mut self, data: &[u8]) -> std::io::Result<()> {
        for block in data.chunks(BLOCK) {
            if block.iter().any(|&b| b != 0) {
                if self.there != self.len {
                    self.file.seek(SeekFrom::Start(self.len))?;
                }
                self.file.write_all(block)?;
                self.there = self.len + block.len() as u64;
            }
            self.len += block.len() as u64;
        }
        Ok(())
    }

    /// @len zeroes at the end of what was written so far; that takes no time, however many.
    pub fn skip(&mut self, len: u64) {
        if let Some(prepare) = self.prepare.take() {
            prepare(&self.file);
        }
        self.len = self.len.saturating_add(len);
    }

    /// The file, its length set: a trailing run of zeroes was only counted.
    pub fn finish(self) -> std::io::Result<File> {
        self.file.set_len(self.len)?;
        Ok(self.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("bcw-sparse-{}-{name}", std::process::id()))
    }

    #[test]
    fn content_is_exact_and_zero_blocks_are_holes() {
        let path = scratch("a");
        let mut want = vec![0u8; 64 * BLOCK + 100];
        want[5] = 1;
        want[40 * BLOCK + 7] = 2;
        let mut f = SparseFile::new(File::create(&path).unwrap(), |_| ());
        for piece in want.chunks(3 * BLOCK + 11) {
            f.write(piece).unwrap();
        }
        drop(f.finish().unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), want);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let allocated = std::fs::metadata(&path).unwrap().blocks() * 512;
            assert!(
                allocated < want.len() as u64 / 4,
                "{allocated} bytes allocated"
            );
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn all_zeroes_and_empty() {
        for len in [0, 1, BLOCK, 3 * BLOCK + 1] {
            let path = scratch(&format!("z{len}"));
            let mut f = SparseFile::new(File::create(&path).unwrap(), |_| ());
            f.write(&vec![0; len]).unwrap();
            drop(f.finish().unwrap());
            assert_eq!(std::fs::read(&path).unwrap(), vec![0; len]);
            std::fs::remove_file(&path).unwrap();
        }
    }
    #[test]
    fn a_hole_of_any_size_takes_no_time_and_is_announced_once() {
        use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
        static ASKED: AtomicU32 = AtomicU32::new(0);
        let path = scratch("hole");
        let mut f = SparseFile::new(File::create(&path).unwrap(), |_| {
            ASKED.fetch_add(1, Relaxed);
        });
        f.write(b"start").unwrap();
        assert_eq!(ASKED.load(Relaxed), 0);
        f.skip(3 * BLOCK as u64);
        f.skip(1);
        f.write(b"end").unwrap();
        f.skip(2);
        drop(f.finish().unwrap());
        assert_eq!(ASKED.load(Relaxed), 1);
        let want = [&b"start"[..], &[0; 3 * BLOCK + 1], b"end", &[0; 2]].concat();
        assert_eq!(std::fs::read(&path).unwrap(), want);

        // more than any file can be: the host refuses it, at the end
        let mut f = SparseFile::new(File::create(&path).unwrap(), |_| ());
        f.skip(u64::MAX);
        f.skip(1);
        assert!(f.finish().is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
