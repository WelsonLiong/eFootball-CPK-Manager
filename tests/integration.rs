use efootball_cpk_manager::cpk_builder::{build_cpk, collect_folder_items};
use efootball_cpk_manager::cpk_unpacker::{
    extract_entries, list_cpk_entries, resolve_cpk_entries,
};
use efootball_cpk_manager::path_resolver::{hash_cpk_path, is_hashed_path};
use std::fs;
use std::path::Path;

const CPK_DIR: &str = r"E:\SteamLibrary\steamapps\common\eFootball\cpk";

#[test]
fn test_hash_cpk_path_matches_known() {
    assert_eq!(
        hash_cpk_path("cpk_dat/common/etc/pesdb/Player.bin"),
        "2cc69818f6676c0264d85501a13be54971ac165a28e7c633026df1c761a687f7"
    );
    assert_eq!(
        hash_cpk_path("common/etc/pesdb/Team.bin"),
        "8f461108fb293574e04a32eb0046b5e629828ad25019dd1a2cc23eda58658e97"
    );
}

#[test]
fn test_resolve_dt200_dt870_dt230_dt240_dt251_100_percent() {
    let dir = Path::new(CPK_DIR);
    if !dir.is_dir() {
        return;
    }
    for (name, expected_hashed) in [
        ("dt200_console_all.cpk", 2947usize),
        ("dt230_console_win.cpk", 131),
        ("dt240_console_all.cpk", 15),
        ("dt251_console_all.cpk", 42),
        ("dt870_console_win.cpk", 49),
    ] {
        let p = dir.join(name);
        let raw = list_cpk_entries(&p).unwrap();
        let (res, r_cnt, h_cnt) = resolve_cpk_entries(raw, Some(&p), None, None);
        assert_eq!(h_cnt, expected_hashed, "{name} hashed count");
        assert_eq!(r_cnt, expected_hashed, "{name} should be 100% resolved");
        assert!(
            res.iter().all(|e| !is_hashed_path(&e.rel_path)),
            "{name} has unresolved hashes"
        );
    }
}

#[test]
fn test_dt870_roundtrip_plain_and_hashed() {
    let dt870 = Path::new(CPK_DIR).join("dt870_console_win.cpk");
    if !dt870.is_file() {
        return;
    }
    let tmp = std::env::temp_dir().join("efootball_cpk_rs_test");
    let _ = fs::remove_dir_all(&tmp);
    let ext_dir = tmp.join("extracted");

    let raw = list_cpk_entries(&dt870).unwrap();
    let (entries, r, h) = resolve_cpk_entries(raw, Some(&dt870), None, None);
    assert_eq!((r, h), (49, 49));
    let (cnt, skipped) = extract_entries(&dt870, &entries, &ext_dir, true, |_, _, _| {}).unwrap();
    assert_eq!((cnt, skipped), (49, 0));

    let items = collect_folder_items(&ext_dir).unwrap();
    assert_eq!(items.len(), 49);

    // 1. Plain rebuild
    let plain_cpk = tmp.join("rebuilt_plain.cpk");
    let built = build_cpk(&items, &plain_cpk, false, true, |_, _, _| {}).unwrap();
    assert_eq!(built, 49);
    let plain_entries = list_cpk_entries(&plain_cpk).unwrap();
    assert_eq!(plain_entries.len(), 49);
    assert!(plain_entries
        .iter()
        .any(|e| e.rel_path == "common/etc/pesdb/Player.bin"));

    // 2. Hashed rebuild -> re-resolve -> 49/49
    let hashed_cpk = tmp.join("rebuilt_hashed.cpk");
    let built_h = build_cpk(&items, &hashed_cpk, true, true, |_, _, _| {}).unwrap();
    assert_eq!(built_h, 49);
    let h_raw = list_cpk_entries(&hashed_cpk).unwrap();
    let (_, hr, hh) = resolve_cpk_entries(h_raw, Some(&hashed_cpk), None, None);
    assert_eq!((hr, hh), (49, 49));

    let _ = fs::remove_dir_all(&tmp);
}
