// SPDX-License-Identifier: GPL-2.0
//! The structures WinFsp 2.x shares with a program, on x86_64. The numbers in the tests are
//! those a C compiler gives for its header.

use std::ffi::c_void;

/// How Windows says what became of a question: an NTSTATUS.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status(pub i32);

impl Status {
    pub const SUCCESS: Status = Status(0);
    pub const BUFFER_OVERFLOW: Status = Status::of(0x8000_0005);
    pub const INVALID_HANDLE: Status = Status::of(0xC000_0008);
    pub const INVALID_DEVICE_REQUEST: Status = Status::of(0xC000_0010);
    pub const END_OF_FILE: Status = Status::of(0xC000_0011);
    pub const NAME_NOT_FOUND: Status = Status::of(0xC000_0034);
    pub const NAME_COLLISION: Status = Status::of(0xC000_0035);
    pub const PATH_NOT_FOUND: Status = Status::of(0xC000_003A);
    pub const WRITE_PROTECTED: Status = Status::of(0xC000_00A2);
    pub const INTERNAL_ERROR: Status = Status::of(0xC000_00E5);
    pub const NOT_A_DIRECTORY: Status = Status::of(0xC000_0103);
    /// What EIO is on Linux.
    pub const IO_ERROR: Status = Status::of(0xC000_0185);
    /// The drive is ending.
    pub const REMOVED: Status = Status::of(0xC000_02B6);

    const fn of(code: u32) -> Status {
        Status(code.cast_signed())
    }

    #[cfg(windows)]
    pub(crate) fn is_error(self) -> bool {
        self.0 < 0
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "0x{:08X}", self.0)
    }
}

pub const ATTRIBUTE_DIRECTORY: u32 = 0x10;
pub const ATTRIBUTE_NORMAL: u32 = 0x80;

/// A file as Windows sees it. Times count 100 ns from the year 1601.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileInfo {
    pub attributes: u32,
    pub reparse_tag: u32,
    pub allocation_size: u64,
    pub file_size: u64,
    pub creation_time: u64,
    pub last_access_time: u64,
    pub last_write_time: u64,
    pub change_time: u64,
    /// The same for two paths only if they are the same file; 0 is no number.
    pub index_number: u64,
    /// WinFsp wants 0.
    pub hard_links: u32,
    pub ea_size: u32,
}

/// What a volume is created with.
#[repr(C)]
pub(crate) struct VolumeParams {
    /// The size of this structure.
    pub version: u16,
    pub sector_size: u16,
    pub sectors_per_unit: u16,
    /// In UTF-16 units.
    pub max_name: u16,
    pub creation_time: u64,
    pub serial_number: u32,
    pub transact_timeout: u32,
    pub irp_timeout: u32,
    pub irp_capacity: u32,
    /// For how many milliseconds Windows may keep what it was told.
    pub info_timeout: u32,
    pub flags: u32,
    pub prefix: [u16; 192],
    pub filesystem: [u16; 16],
    /// Timeouts for single kinds of answers, instead of info_timeout, and what is reserved.
    pub more: [u32; 12],
}

/// The bits of VolumeParams::flags that are used here.
pub(crate) mod flags {
    pub const CASE_PRESERVED: u32 = 1 << 1;
    pub const UNICODE: u32 = 1 << 2;
    pub const READ_ONLY: u32 = 1 << 9;
    /// No cleanup() for a file that nobody changed.
    pub const CLEANUP_IF_MODIFIED: u32 = 1 << 10;
    /// What open() gives stands for this one opening, not for the file.
    pub const CONTEXT_OF_OPENING: u32 = 1 << 16;
}

#[repr(C)]
pub(crate) struct VolumeInfo {
    pub total: u64,
    pub free: u64,
    /// In bytes.
    pub label_len: u16,
    pub label: [u16; 32],
}

/// An entry of a directory without its name, which follows it.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct DirInfo {
    /// With the name.
    pub size: u16,
    pub info: FileInfo,
    pub next: [u64; 3],
}

/// The most UTF-16 units of a name.
pub(crate) const MAX_NAME: usize = 255;

/// The bytes that an entry whose name has @units takes in the answer to a list().
#[must_use]
pub const fn entry_size(units: usize) -> usize {
    (size_of::<DirInfo>() + 2 * units).next_multiple_of(8)
}

/// WinFsp's own record of a volume: its first fields, for a pointer only.
#[repr(C)]
pub(crate) struct FileSystem {
    pub version: u16,
    /// Ours to use.
    pub context: *mut c_void,
}

/// The name of a file, up to a zero.
pub(crate) type Name = *const u16;
/// What open() gave.
pub(crate) type Context = *mut c_void;
pub(crate) type Fs = *mut FileSystem;

/// Stands for every function that would write. It takes no argument and is called with some:
/// on x86_64 Windows it is the caller that puts them away, so one that ignores them is safe.
pub(crate) type Refusal = Option<extern "C" fn() -> Status>;
/// A function that is left out, as WinFsp allows.
pub(crate) type Unused = Option<extern "C" fn()>;

/// What WinFsp calls, in its order.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Interface {
    pub volume_info: Option<unsafe extern "C" fn(Fs, *mut VolumeInfo) -> Status>,
    pub set_label: Refusal,
    pub security_by_name:
        Option<unsafe extern "C" fn(Fs, Name, *mut u32, *mut c_void, *mut usize) -> Status>,
    pub create: Refusal,
    pub open:
        Option<unsafe extern "C" fn(Fs, Name, u32, u32, *mut Context, *mut FileInfo) -> Status>,
    pub overwrite: Refusal,
    pub cleanup: Unused,
    pub close: Option<unsafe extern "C" fn(Fs, Context)>,
    pub read: Option<unsafe extern "C" fn(Fs, Context, *mut c_void, u64, u32, *mut u32) -> Status>,
    pub write: Refusal,
    pub flush: Unused,
    pub file_info: Option<unsafe extern "C" fn(Fs, Context, *mut FileInfo) -> Status>,
    pub set_basic_info: Refusal,
    pub set_file_size: Refusal,
    pub can_delete: Refusal,
    pub rename: Refusal,
    pub security: Option<unsafe extern "C" fn(Fs, Context, *mut c_void, *mut usize) -> Status>,
    pub set_security: Refusal,
    pub read_directory:
        Option<unsafe extern "C" fn(Fs, Context, Name, Name, *mut c_void, u32, *mut u32) -> Status>,
    pub resolve_reparse_points: Unused,
    pub reparse_point: Unused,
    pub set_reparse_point: Refusal,
    pub delete_reparse_point: Refusal,
    pub stream_info: Unused,
    pub dir_info_by_name: Unused,
    pub control: Unused,
    pub set_delete: Refusal,
    pub create_ex: Refusal,
    pub overwrite_ex: Refusal,
    pub ea: Unused,
    pub set_ea: Refusal,
    pub obsolete: Unused,
    pub dispatcher_stopped: Option<unsafe extern "C" fn(Fs, u8)>,
    pub reserved: [Unused; 31],
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn the_structures_have_the_layout_of_winfsp_2_2() {
        assert_eq!(size_of::<VolumeParams>(), 504);
        assert_eq!(offset_of!(VolumeParams, creation_time), 8);
        assert_eq!(offset_of!(VolumeParams, serial_number), 16);
        assert_eq!(offset_of!(VolumeParams, irp_timeout), 24);
        assert_eq!(offset_of!(VolumeParams, info_timeout), 32);
        assert_eq!(offset_of!(VolumeParams, flags), 36);
        assert_eq!(offset_of!(VolumeParams, prefix), 40);
        assert_eq!(offset_of!(VolumeParams, filesystem), 424);
        assert_eq!(offset_of!(VolumeParams, more), 456);

        assert_eq!(size_of::<VolumeInfo>(), 88);
        assert_eq!(offset_of!(VolumeInfo, label_len), 16);
        assert_eq!(offset_of!(VolumeInfo, label), 18);

        assert_eq!(size_of::<FileInfo>(), 72);
        assert_eq!(offset_of!(FileInfo, allocation_size), 8);
        assert_eq!(offset_of!(FileInfo, creation_time), 24);
        assert_eq!(offset_of!(FileInfo, change_time), 48);
        assert_eq!(offset_of!(FileInfo, index_number), 56);
        assert_eq!(offset_of!(FileInfo, hard_links), 64);
        assert_eq!(offset_of!(FileInfo, ea_size), 68);

        assert_eq!(size_of::<DirInfo>(), 104);
        assert_eq!(offset_of!(DirInfo, info), 8);

        assert_eq!(offset_of!(FileSystem, context), 8);
    }

    #[test]
    fn every_function_is_at_its_place() {
        assert_eq!(size_of::<Interface>(), 512);
        for (at, want) in [
            (offset_of!(Interface, volume_info), 0),
            (offset_of!(Interface, set_label), 8),
            (offset_of!(Interface, security_by_name), 16),
            (offset_of!(Interface, create), 24),
            (offset_of!(Interface, open), 32),
            (offset_of!(Interface, overwrite), 40),
            (offset_of!(Interface, close), 56),
            (offset_of!(Interface, read), 64),
            (offset_of!(Interface, write), 72),
            (offset_of!(Interface, file_info), 88),
            (offset_of!(Interface, set_basic_info), 96),
            (offset_of!(Interface, set_file_size), 104),
            (offset_of!(Interface, can_delete), 112),
            (offset_of!(Interface, rename), 120),
            (offset_of!(Interface, security), 128),
            (offset_of!(Interface, set_security), 136),
            (offset_of!(Interface, read_directory), 144),
            (offset_of!(Interface, set_reparse_point), 168),
            (offset_of!(Interface, delete_reparse_point), 176),
            (offset_of!(Interface, set_delete), 208),
            (offset_of!(Interface, create_ex), 216),
            (offset_of!(Interface, overwrite_ex), 224),
            (offset_of!(Interface, set_ea), 240),
            (offset_of!(Interface, dispatcher_stopped), 256),
        ] {
            assert_eq!(at, want);
        }
    }

    #[test]
    fn an_entry_takes_a_multiple_of_8_bytes() {
        assert_eq!([0, 1, 4, 5].map(entry_size), [104, 112, 112, 120]);
    }
}
