// SPDX-License-Identifier: GPL-2.0
//! Files with holes.

use std::fs::File;
use std::io;
use std::os::windows::io::AsRawHandle;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;

/// From now on what is skipped in @file, which is open for writing, takes no room. An error if
/// the disk has no such files: exFAT and FAT do not.
pub fn set(file: &File) -> io::Result<()> {
    let (none, mut returned) = (std::ptr::null_mut(), 0);
    // SAFETY: the handle is open, it takes and gives no data, and does not wait: the file was not
    // opened for overlapped use.
    let done = unsafe {
        DeviceIoControl(
            file.as_raw_handle(),
            FSCTL_SET_SPARSE,
            none,
            0,
            none,
            0,
            &mut returned,
            none.cast(),
        )
    };
    match done {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

    /// Wine takes the call and makes no difference; what room a hole takes shows only on NTFS.
    #[test]
    fn a_file_with_a_hole_is_the_same_file() {
        let path = std::env::temp_dir().join(format!("winfsp-sparse-{}", std::process::id()));
        let mut file = File::create(&path).unwrap();
        let _ = set(&file);
        file.seek(SeekFrom::Start(1 << 20)).unwrap();
        file.write_all(b"end").unwrap();
        file.set_len((1 << 21) + 1).unwrap();
        drop(file);
        let data = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(data.len(), (1 << 21) + 1);
        assert_eq!(&data[1 << 20..(1 << 20) + 3], b"end");
        assert_eq!(data.iter().filter(|&&b| b != 0).count(), 3);
    }
}
