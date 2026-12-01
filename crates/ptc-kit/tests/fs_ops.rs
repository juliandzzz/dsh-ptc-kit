use std::fs;
use std::path::PathBuf;

use ptc_kit::fs_ops::read_file_range;
use ptc_kit::hash::line_hash;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ptc-kit-fs-ops-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn read_file_range_hashes_slices_and_rejects_binary_and_oob() {
    let dir = temp_dir("read");
    let txt = dir.join("sample.txt");
    fs::write(&txt, "alpha\nbeta\ngamma\ndelta\n").unwrap();

    let full = read_file_range(&txt, "sample.txt", None, None);
    assert!(full.ok);
    assert_eq!(full.total_lines, 4);
    assert_eq!(full.lines.len(), 4);
    assert_eq!(full.lines[1].line_ref, format!("2#{}", line_hash("beta")));

    let sliced = read_file_range(&txt, "sample.txt", Some(2), Some(3));
    assert!(sliced.ok);
    assert_eq!(sliced.lines.len(), 2);
    assert_eq!(sliced.lines[0].number, 2);
    assert_eq!(sliced.lines[1].text, "gamma");

    let oob = read_file_range(&txt, "sample.txt", Some(10), Some(20));
    assert!(oob.ok);
    assert_eq!(oob.total_lines, 4);
    assert!(oob.lines.is_empty());

    let bin = dir.join("blob.bin");
    fs::write(&bin, [0u8, 1, 2, 3]).unwrap();
    let bin_res = read_file_range(&bin, "blob.bin", None, None);
    assert!(!bin_res.ok);
    assert!(bin_res.error.unwrap().contains("binary file"));

    let _ = fs::remove_dir_all(&dir);
}

