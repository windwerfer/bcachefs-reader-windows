// SPDX-License-Identifier: GPL-2.0
//! What can be read of a file around the places that cannot.

use crate::out::Out;
use crate::walk::{File, Tree};
use std::io;
use std::ops::Range;

/// @range of @file, whose read failed, read again in parts: its data to @out, a hole
/// where nothing could be read, and how many bytes those are. One read for each
/// part that the image says it may be cut into, whatever is bad.
pub fn salvage(
    img: &dyn Tree,
    file: File<'_>,
    range: Range<u64>,
    out: &mut dyn Out,
) -> io::Result<u64> {
    let mut bounds = img.cuts(file, range.clone()).unwrap_or_else(|| {
        // to come near the end of the damaged node
        let step = (img.piece() / 16).max(1);
        range.clone().step_by(step as usize).collect()
    });
    bounds.retain(|c| range.contains(c));
    bounds.push(range.start);
    bounds.sort_unstable();
    bounds.dedup();
    let ends = bounds.iter().skip(1).copied().chain([range.end]);

    let mut missing = 0;
    for (start, end) in bounds.iter().copied().zip(ends) {
        match img.read(file, start..end) {
            Ok(part) => out.write(&part)?,
            Err(_) => {
                missing += end - start;
                out.skip(end - start);
            }
        }
    }
    Ok(missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_tree::{PIECE, TestTree};
    use crate::walk::resolve;

    const EXTENT: usize = PIECE / 8;

    /// What was written, and how much of it was skipped.
    #[derive(Default)]
    struct Got {
        data: Vec<u8>,
        skipped: u64,
    }

    impl Out for Got {
        fn write(&mut self, data: &[u8]) -> io::Result<()> {
            self.data.extend(data);
            Ok(())
        }

        fn skip(&mut self, len: u64) {
            self.data.resize(self.data.len() + len as usize, 0);
            self.skipped += len;
        }

        fn finish(self: Box<Self>) -> io::Result<std::fs::File> {
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// salvage() of all of @img's file f: its data, and what is missing, each byte of it skipped.
    fn all_of(img: &TestTree, len: usize) -> (Vec<u8>, u64) {
        let (inum, bi) = resolve(img, &[b"f".to_vec()]).unwrap();
        let mut got = Got::default();
        let missing = salvage(img, (inum, &bi), 0..len as u64, &mut got).unwrap();
        assert_eq!(got.skipped, missing);
        (got.data, missing)
    }

    /// What salvage() gives of a file of @data with the extents @bad: its data,
    /// what is missing, and how many reads it took.
    fn salvaged(data: &[u8], bad: &[usize]) -> (Vec<u8>, u64, u64) {
        let img = TestTree::new().file_bad("f", data, EXTENT, bad);
        let (got, missing) = all_of(&img, data.len());
        (got, missing, img.reads())
    }

    #[test]
    fn only_the_bad_extents_are_missing_wherever_they_are() {
        let data: Vec<u8> = (0..PIECE - 100).map(|i| (i % 251) as u8 + 1).collect();
        for bad in [
            &[0][..],
            &[3],
            &[7],
            &[0, 7],
            &[1, 2, 5],
            &[0, 1, 2, 3, 4, 5, 6, 7],
        ] {
            let mut want = data.clone();
            for b in bad {
                let end = want.len().min((b + 1) * EXTENT);
                want[b * EXTENT..end].fill(0);
            }
            let zeroes = want.iter().filter(|&&b| b == 0).count() as u64;
            let (got, missing, _) = salvaged(&data, bad);
            assert_eq!(missing, zeroes, "{bad:?}");
            assert!(got == want, "{bad:?}");
        }
    }

    #[test]
    fn thousands_of_bad_places_take_one_read_for_each_part() {
        let data = vec![7; 4096 * EXTENT];
        let every_other: Vec<_> = (0..4096).step_by(2).collect();
        let (_, missing, reads) = salvaged(&data, &every_other);
        assert_eq!(missing, data.len() as u64 / 2);
        assert_eq!(reads, 4096);
    }

    #[test]
    fn cuts_that_make_no_sense_change_nothing() {
        let data = vec![7; 3 * EXTENT];
        let img = TestTree::new().file_bad("f", &data, EXTENT, &[1]).cut_at(&[
            u64::MAX,
            1024,
            0,
            1024,
            512,
            9999,
        ]);
        let (got, missing) = all_of(&img, data.len());
        assert_eq!((got.len(), missing), (data.len(), EXTENT as u64));
    }
}
