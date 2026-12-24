#![cfg(target_os = "windows")]

#[test]
fn desktop_binary_uses_the_windows_gui_subsystem() {
    let image = std::fs::read(env!("CARGO_BIN_EXE_mdfast")).expect("read mdfast executable");
    assert!(image.len() >= 0x40, "missing DOS header");
    assert_eq!(&image[..2], b"MZ");

    let pe_offset = u32::from_le_bytes(image[0x3c..0x40].try_into().unwrap()) as usize;
    let optional_header = pe_offset
        .checked_add(24)
        .expect("PE header offset overflow");
    assert!(image.len() >= optional_header + 70, "truncated PE header");
    assert_eq!(&image[pe_offset..pe_offset + 4], b"PE\0\0");

    // The Subsystem field is at offset 68 in both PE32 and PE32+ optional headers.
    let subsystem = u16::from_le_bytes(
        image[optional_header + 68..optional_header + 70]
            .try_into()
            .unwrap(),
    );
    assert_eq!(subsystem, 2, "expected IMAGE_SUBSYSTEM_WINDOWS_GUI");
}
