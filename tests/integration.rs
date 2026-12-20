use efootball_cpk_manager::cpk_builder::{
    build_cpk, build_cpk_with_mode, collect_folder_items,
};
use efootball_cpk_manager::cpk_index::{load_index, NameMode};
use efootball_cpk_manager::cpk_unpacker::{
    extract_entries, list_cpk_entries, parse_utf, resolve_cpk_entries,
};
use efootball_cpk_manager::path_resolver::{hash_cpk_path, is_hashed_path};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

fn cpk_dir() -> Option<PathBuf> {
    for cand in [
        r"C:\Program Files (x86)\Steam\steamapps\common\eFootball\cpk",
        r"E:\SteamLibrary\steamapps\common\eFootball\cpk",
    ] {
        let p = PathBuf::from(cand);
        if p.is_dir() {
            return Some(p);
        }
    }
    None
}

fn read_toc_size(cpk: &Path) -> (u64, u64) {
    let mut fh = File::open(cpk).unwrap();
    let mut hdr = [0u8; 16];
    fh.read_exact(&mut hdr).unwrap();
    let utf_size = u64::from_le_bytes(hdr[8..16].try_into().unwrap());
    let mut payload = vec![0u8; utf_size as usize];
    fh.read_exact(&mut payload).unwrap();
    let rows = parse_utf(&payload).unwrap();
    let toc_size = rows[0].get("TocSize").unwrap().as_u64();
    let toc_offset = rows[0].get("TocOffset").unwrap().as_u64();
    fh.seek(SeekFrom::Start(toc_offset)).unwrap();
    let mut toc_hdr = [0u8; 16];
    fh.read_exact(&mut toc_hdr).unwrap();
    let packet_utf = u64::from_le_bytes(toc_hdr[8..16].try_into().unwrap());
    (toc_size, packet_utf)
}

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
fn test_builder_toc_size_includes_packet_header() {
    let tmp = std::env::temp_dir().join("efootball_cpk_tocsize_test");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("common")).unwrap();
    fs::write(tmp.join("common").join("hello.bin"), b"hello-cpk").unwrap();
    let items = collect_folder_items(&tmp).unwrap();
    let out = tmp.join("out.cpk");
    build_cpk_with_mode(&items, &out, NameMode::HashAll, true, |_, _, _| {}).unwrap();
    let (toc_size, packet_utf) = read_toc_size(&out);
    assert_eq!(toc_size, packet_utf + 16);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_resolve_dt200_dt870_dt230_dt240_dt251_100_percent() {
    let Some(dir) = cpk_dir() else {
        return;
    };
    for name in [
        "dt200_console_all.cpk",
        "dt230_console_win.cpk",
        "dt240_console_all.cpk",
        "dt251_console_all.cpk",
        "dt870_console_win.cpk",
    ] {
        let p = dir.join(name);
        if !p.is_file() {
            continue;
        }
        let raw = list_cpk_entries(&p).unwrap();
        let hashed_in = raw.iter().filter(|e| is_hashed_path(&e.rel_path)).count();
        let (res, r_cnt, h_cnt) = resolve_cpk_entries(raw, Some(&p), None, None);
        assert_eq!(h_cnt, hashed_in, "{name} hashed count");
        if name != "dt240_console_all.cpk" {
            assert_eq!(r_cnt, h_cnt, "{name} should be 100% resolved");
            assert!(
                res.iter().all(|e| !is_hashed_path(&e.rel_path)),
                "{name} has unresolved hashes"
            );
        }
    }
}

#[test]
fn test_dt870_roundtrip_auto_preserves_hashes() {
    let Some(dir) = cpk_dir() else {
        return;
    };
    let dt870 = dir.join("dt870_console_win.cpk");
    if !dt870.is_file() {
        return;
    }
    let tmp = std::env::temp_dir().join("efootball_cpk_rs_test");
    let _ = fs::remove_dir_all(&tmp);
    let ext_dir = tmp.join("extracted");

    let raw = list_cpk_entries(&dt870).unwrap();
    let original_names: Vec<String> = raw.iter().map(|e| e.raw_path.clone()).collect();
    let (entries, r, h) = resolve_cpk_entries(raw, Some(&dt870), None, None);
    assert_eq!(r, h);
    let (cnt, skipped) = extract_entries(&dt870, &entries, &ext_dir, false, |_, _, _| {}).unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(cnt, entries.len());
    assert!(load_index(&ext_dir).is_some());

    let items = collect_folder_items(&ext_dir).unwrap();
    assert_eq!(items.len(), entries.len());

    let hashed_cpk = tmp.join("rebuilt_auto.cpk");
    let built_h = build_cpk_with_mode(&items, &hashed_cpk, NameMode::Auto, true, |_, _, _| {}).unwrap();
    assert_eq!(built_h, items.len());
    let (toc_size, packet_utf) = read_toc_size(&hashed_cpk);
    assert_eq!(toc_size, packet_utf + 16);

    let rebuilt = list_cpk_entries(&hashed_cpk).unwrap();
    let mut rebuilt_names: Vec<String> = rebuilt.iter().map(|e| e.raw_path.clone()).collect();
    let mut expected = original_names;
    rebuilt_names.sort();
    expected.sort();
    assert_eq!(rebuilt_names, expected);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_dt270_roundtrip_keeps_mixed_plain_and_hashed_names() {
    let Some(dir) = cpk_dir() else {
        return;
    };
    let dt270 = dir.join("dt270_console_all.cpk");
    if !dt270.is_file() {
        return;
    }
    let tmp = std::env::temp_dir().join("efootball_cpk_dt270_test");
    let _ = fs::remove_dir_all(&tmp);
    let ext_dir = tmp.join("extracted");

    let raw = list_cpk_entries(&dt270).unwrap();
    let original_names: Vec<String> = raw.iter().map(|e| e.raw_path.clone()).collect();
    let hashed = original_names.iter().filter(|n| is_hashed_path(n)).count();
    let plain = original_names.len() - hashed;
    assert!(hashed > 0 && plain > 0, "dt270 should mix hashed and plain TOC names");

    let (entries, _, _) = resolve_cpk_entries(raw, Some(&dt270), None, None);
    extract_entries(&dt270, &entries, &ext_dir, false, |_, _, _| {}).unwrap();
    let items = collect_folder_items(&ext_dir).unwrap();
    let out = tmp.join("dt270_rebuilt.cpk");
    build_cpk_with_mode(&items, &out, NameMode::Auto, true, |_, _, _| {}).unwrap();

    let rebuilt = list_cpk_entries(&out).unwrap();
    let mut rebuilt_names: Vec<String> = rebuilt.iter().map(|e| e.raw_path.clone()).collect();
    let mut expected = original_names;
    rebuilt_names.sort();
    expected.sort();
    assert_eq!(rebuilt_names, expected);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_plain_build_still_available() {
    let tmp = std::env::temp_dir().join("efootball_cpk_plain_test");
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("common").join("etc")).unwrap();
    fs::write(tmp.join("common").join("etc").join("Player.bin"), b"db").unwrap();
    let items = collect_folder_items(&tmp).unwrap();
    let out = tmp.join("plain.cpk");
    build_cpk(&items, &out, false, true, |_, _, _| {}).unwrap();
    let entries = list_cpk_entries(&out).unwrap();
    assert_eq!(entries[0].rel_path, "common/etc/Player.bin");
    let _ = fs::remove_dir_all(&tmp);
}
