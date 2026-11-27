#![cfg(windows)]

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

#[link(name = "shell32")]
extern "system" {
    fn ExtractIconExW(
        path: *const u16,
        index: i32,
        large: *mut usize,
        small: *mut usize,
        count: u32,
    ) -> u32;
}

#[test]
fn windows_shell_finds_the_application_icon() {
    let path: Vec<u16> = Path::new(env!("CARGO_BIN_EXE_code-flow"))
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // Index -1 with null outputs asks the shell for the number of icon groups.
    let groups = unsafe {
        ExtractIconExW(
            path.as_ptr(),
            -1,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        )
    };
    assert_eq!(groups, 1);
}
