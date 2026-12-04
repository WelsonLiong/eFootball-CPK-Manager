//! Konami eFootball CPK path-hash resolver (SHA256(UPPERCASE(rel_path))).

use crate::cpk_unpacker::{list_cpk_entries, CpkEntry};
use flate2::read::ZlibDecoder;
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const PREFIX_REWRITES: [(&str, &str); 5] = [
    ("cpk_dat/xxx/", "---/"),
    ("cpk_dat/", ""),
    ("cpk_snd/xxx/", "---/"),
    ("cpk_snd/", ""),
    ("dt870/xxx/", "---/"),
];

const BUILTIN_PESDB_FILES: &[&str] = &[
    "Ball.bin",
    "BallCondition.bin",
    "Boots.bin",
    "CategoryTeamList.bin",
    "City.bin",
    "Coach.bin",
    "CoachBooster.bin",
    "CoachDeleteList.bin",
    "CoachLink.bin",
    "CoachTactics.bin",
    "CoachTacticsFormation.bin",
    "CoachVariationDetail.bin",
    "Combination.bin",
    "CompetitionBerth.bin",
    "CompetitionEntry.bin",
    "CompetitionSlots.bin",
    "CompetitionTournament.bin",
    "CompetitionTournamentAssignment.bin",
    "CompetitionTournamentDetail.bin",
    "CompetitionTournamentPosition.bin",
    "CompetitionTournamentPositionFor3Rd.bin",
    "CompetitionUnit.bin",
    "Country.bin",
    "Derby.bin",
    "GameDefine.bin",
    "Glove.bin",
    "Player.bin",
    "PlayerAssignment.bin",
    "PlayerBooster.bin",
    "PlayerDeleteList.bin",
    "PlayerSkill.bin",
    "PlayerVariationAdditionalInfo.bin",
    "PlayerVariationDetail.bin",
    "PlayerVariationPrSkill.bin",
    "PlayerWeekly.bin",
    "Playstyle.bin",
    "SpecialPlayerAssignment.bin",
    "SpecialPlayerAssignmentKind.bin",
    "Stadium.bin",
    "StadiumOrder.bin",
    "StadiumOrderInConfederation.bin",
    "StadiumWeight.bin",
    "Tactics.bin",
    "TacticsFormation.bin",
    "Team.bin",
    "TeamColor.bin",
    "TeamWeekly.bin",
    "Weather.bin",
];

const BUILTIN_STATIC_PATHS: &[&str] = &[
    "dummy.txt",
    "common/credit/credit.bin",
    "common/etc/StadiumEditParam.bin",
    "common/etc/TeamColor.bin",
    "common/etc/st_bill_config.xml",
    "common/etc/appearance/BootsHighCut.bin",
    "common/etc/appearance/BootsList.bin",
    "common/etc/appearance/GloveList.bin",
    "common/etc/appearance/PlayerAppearance.bin",
    "common/etc/appearance/RefereeAppearance.bin",
    "common/etc/cacert.pem",
    "common/etc/data_st_list.bin",
    "common/etc/playercard/filenameConvTable.csv",
    "common/etc/saveicon/Large/SaveIconbroken.png",
    "common/etc/saveicon/Large/SaveIconempty.png",
    "common/etc/saveicon/Large/SaveIconnew.png",
    "common/etc/saveicon/Large/SaveIconsystem.png",
    "common/etc/saveicon/Small/SaveIconbroken.png",
    "common/etc/saveicon/Small/SaveIconempty.png",
    "common/etc/saveicon/Small/SaveIconnew.png",
    "common/etc/saveicon/Small/SaveIconsystem.png",
    "common/etc/uniform/BadgeData.bin",
    "common/etc/uniform/CompetitionBadge.bin",
    "common/etc/uniform/badge/BadgeData.bin",
    "common/etc/uniform/team/RefereeColor.bin",
    "common/etc/uniform/team/UniColor.bin",
    "common/etc/uniform/team/UniNameFontPermissions.bin",
    "common/etc/uniform/team/referee/108_DEF_4th_realUni.bin",
    "common/etc/uniform/team/referee/5082_DEF_3rd_realUni.bin",
    "common/etc/uniform/team/referee/5082_DEF_4th_realUni.bin",
    "common/etc/uniform/team/referee/5082_DEF_6th_realUni.bin",
    "common/etc/version/version_dp.bin",
    "common/match/constant/constant_ballPerson.bin",
    "common/match/constant/constant_match.bin",
    "common/match/constant/constant_pathToGlory.bin",
    "common/match/constant/constant_player.bin",
    "common/match/constant/constant_positionPK.bin",
    "common/match/constant/constant_stadium.bin",
    "common/match/constant/constant_sugoroku.bin",
    "common/match/constant/constant_team.bin",
    "common/match/constant/constant_tutorial.bin",
    "common/match/constant/constant_tutorialConsole.bin",
    "common/match/constant/constant_tutorialMobile.bin",
    "common/mob/control/mob_anime_control.txt",
    "common/render/model/MontageMeshMatchData_UE5.bin",
    "common/sound/version/dt550_console_all.json",
    "common/script/flow/Common/ContentList/Group/GroupOverwriteBingo.json",
    "common/script/flow/Community/GroupEntryCommunityFromUserDetail.json",
    "common/script/flow/FirstFlow/ProcStart.json",
    "common/script/flow/Match/MatchOnline.json",
    "common/script/flow/Match/OpeningDemo/OpeningDemoSetting.json",
    "common/script/flow/Match/Result/MatchResultCoopStats.json",
    "common/script/flow/MyClub/Achievement/AchievementTaskList/AchievementTaskList.json",
    "common/script/flow/MyClub/Achievement/AchievementTaskList/GruopAchievementTaskListStingingMatching.json",
    "common/script/flow/MyClub/Achievement/SelectAchieveMentTypeContract.json",
    "common/script/flow/MyClub/Contract/PlayerDetailBannerMobile.json",
    "common/script/flow/MyClub/Contract/PlayerDetailMobile.json",
    "common/script/flow/MyClub/Match/PvpLeague/GroupPvpLeagueRoot.json",
    "common/script/flow/MyClub/Pack/PackContentListTopMenu.json",
    "common/script/flow/MyClub/Squad/MenuMyClubSquadMatchPlan.json",
    "common/script/flow/Online/EvCompe/EventCompe/MenuEvCompeEventCompeTeamSelect.json",
    "common/script/flow/Online/EvCompe/GroupEvCompeInitRoot.json",
    "common/script/flow/Online/EvCompe/GroupLeague/MenuEvCompeTeamSelect.json",
    "common/script/flow/Online/EvCompe/Ranking/MenuEvCompeFastGoalRankingSelf.json",
    "common/script/flow/Online/EvCompe/RecordEvent/MenuEvCompeEventSettings.json",
    "common/script/flow/Online/EvCompe/TourPvp/MenuEvCompeTeamSelect.json",
    "common/script/flow/Online/EvCompe/Tournament/MenuEvCompeTeamSelect.json",
    "common/script/flow/Online/League/GroupLeagueInitRoot.json",
    "common/script/flow/Online/Lobby/MenuLobbyRoomMatchDummy.json",
    "common/script/flow/Online/Lobby/StrikeArena/ProcLobbySetStrikeArena.json",
    "common/script/flow/Online/LoginBonus/Achievement/GroupEntryCoachDetailAchievement.json",
    "common/script/flow/Online/LoginBonus/Achievement/GroupEntryPlayerDetailAchievement.json",
    "common/script/flow/Online/LoginBonus/Achievement/GroupEntryUniformAchievement.json",
    "common/script/flow/Online/LoginBonus/LoginBonusPlayerList.json",
    "common/script/flow/Online/Match/MatchMatchMenu.json",
    "common/script/flow/Online/MatchPass/GroupEntryMatchPassMatchPreset.json",
    "common/script/flow/Online/UserCompe/CompeInfo/GroupUserCompeInfoSelectFromEntryLobby.json",
    "common/script/flow/Online/UserCompe/CompeInfo/GroupUserCompeTournamentFromInfoSelect.json",
    "common/script/flow/Online/UserCompe/MenuUserCompeMatchProgressDetail.json",
    "common/script/flow/Online/UserCompe/MenuUserCompeTeamSelect.json",
    "common/script/flow/Online/UserCompe/UserList/GroupUserCompeUserListFromMain.json",
    "common/script/flow/Online/UserCompe/UserList/GroupUserCompeUserListFromMainTournament.json",
    "common/script/flow/Online/WorldTour/ProcWorldTourRestart.json",
    "common/script/flow/Shop/Coin/GroupShopCoinMatchPass.json",
    "common/script/flow/TopMenu/GroupEntryPlayerDetailTopMenu.json",
    "common/script/flow/TopMenu/TopMenuTraining.json",
];

const ANIME_TABLE_EXTRA: &[&str] = &[
    "AnimationData.bin",
    "BallData.bin",
    "CancelData.bin",
    "CategoryData.bin",
    "DemoConnectData.bin",
    "FootType.bin",
    "Freemove.bin",
    "Freemoveoption.bin",
    "JumpData.bin",
    "KickData.bin",
    "Leftheelcycle.bin",
    "Lefttoecycle.bin",
    "Motionmatchingmovedata.bin",
    "NoballFootprintInfo.bin",
    "NoballFrameInfo.bin",
    "NoballMotionInfo.bin",
    "PersonalizedData.bin",
    "PivotInfo.bin",
    "Rightheelcycle.bin",
    "Righttoecycle.bin",
    "Risetypedata.bin",
    "RotData.bin",
    "Seamlessanimeinfo.bin",
    "Slidedribble.bin",
];

const ANIME_EXTRA_PATHS: &[&str] = &[
    "common/anime/FoxAnim/goal_hit.geom",
    "common/anime/FoxAnim/hit_stand_0001.geom",
    "common/anime/FoxAnim/mob_high_anim_skel.ask",
    "common/anime/FoxAnim/mob_high_render_skel.ask",
    "common/anime/FoxAnim/mob_high_skel.frig",
    "common/anime/FoxAnim/pes_standFlag_150120.frig",
    "common/anime/FoxAnim/standFlag_anim_skel.ask",
    "common/anime/FoxAnim/standFlag_render_skel.ask",
    "common/anime/Mbinfo/bin/Animation.bin",
    "common/anime/Mbinfo/bin/DivertInfo.bin",
    "common/anime/Mbinfo/bin/EqualPartsPosInfo.bin",
    "common/anime/Mbinfo/bin/MatchAnimeDefinedatatable.bin",
    "common/anime/Mbinfo/bin/MoveAdjustInfo.bin",
    "common/anime/Mbinfo/bin/PivotFixData.bin",
];

const LANG_CODES: &[&str] = &[
    "ags", "ara", "bra", "can", "chi", "chl", "eng", "fra", "ger", "gre", "hin", "ind", "ita",
    "jpn", "kor", "man", "mex", "msa", "nld", "por", "rus", "spa", "swe", "tha", "tur", "use",
    "zha",
];

const UNIFORM_TAGS: &[&str] = &["DEF", "ACL", "ACN", "WCA", "AC", "ANC"];
const UNIFORM_SLOTS: &[&str] = &[
    "1st", "2nd", "3rd", "4th", "5th", "6th", "7th", "8th", "9th", "GK1st", "GK2nd", "GK3rd",
    "GK4th",
];

static EXE_SCAN_CACHE: OnceLock<Mutex<HashMap<(String, u64), Vec<String>>>> = OnceLock::new();

pub fn is_hashed_path(rel_path: &str) -> bool {
    rel_path.len() == 64 && rel_path.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn normalize_cpk_path(path: &str) -> String {
    let cleaned = path.replace('\\', "/");
    let cleaned = cleaned.trim_start_matches('/');
    let lower = cleaned.to_ascii_lowercase();
    for (src, dst) in PREFIX_REWRITES {
        if lower.starts_with(src) {
            return format!("{dst}{}", &cleaned[src.len()..]);
        }
    }
    cleaned.to_string()
}

pub fn hash_cpk_path(path: &str) -> String {
    let rel = normalize_cpk_path(path);
    sha256_upper(&rel)
}

fn sha256_upper(rel: &str) -> String {
    let mut hasher = Sha256::new();
    for b in rel.bytes() {
        hasher.update([b.to_ascii_uppercase()]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in digest {
        hex.push(HEX[(byte >> 4) as usize] as char);
        hex.push(HEX[(byte & 0xF) as usize] as char);
    }
    hex
}

pub fn detect_efootball_exe(cpk_path: &Path) -> Option<PathBuf> {
    let abs = fs::canonicalize(cpk_path).unwrap_or_else(|_| cpk_path.to_path_buf());
    for parent in [abs.parent(), abs.parent().and_then(|p| p.parent())]
        .into_iter()
        .flatten()
    {
        let cand = parent
            .join("eFootball")
            .join("Binaries")
            .join("Win64")
            .join("eFootball.exe");
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn decrypt_wesys_payload(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.len() < 16 || &raw[3..8] != b"WESYS" {
        return None;
    }
    let variant = raw[1] & 0x0F;
    let compressed = (raw[2] & 0x01) != 0;
    let encrypted = ((raw[2] >> 1) & 0x01) != 0;
    let payload_size = u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]) as usize;
    let dec_size = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
    if 16 + payload_size > raw.len() {
        return None;
    }
    let mut body = raw[16..16 + payload_size].to_vec();

    if encrypted {
        let (mut x, mut y, mut z): (u32, u32, u32) = match variant {
            0 => (0, 0, 0),
            1 => (0x168EA000, 0x2E2AA6F2, 0x0CC8DCD3),
            2 => (0xED5B2960, 0x4A523B4E, 0xF3A31BAD),
            _ => return None,
        };
        let mut w: u32 = (dec_size << 16) | (payload_size as u32);
        for chunk in body.chunks_exact_mut(4) {
            let t = x ^ (x << 11);
            x = y;
            y = z;
            z = w;
            let eax = (w >> 11) ^ t;
            let eax = (eax >> 8) ^ t;
            w ^= eax;
            let word = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) ^ w;
            chunk.copy_from_slice(&word.to_le_bytes());
        }
    }

    if compressed {
        let mut decoder = ZlibDecoder::new(&body[..]);
        let mut out = Vec::with_capacity(dec_size as usize);
        decoder.read_to_end(&mut out).ok()?;
        Some(out)
    } else {
        Some(body)
    }
}

fn extract_flow_targets_from_cpk(path: &Path, entries_opt: Option<&[CpkEntry]>) -> HashSet<String> {
    let mut found = HashSet::new();
    let owned;
    let entries = match entries_opt {
        Some(e) => e,
        None => match list_cpk_entries(path) {
            Ok(v) => {
                owned = v;
                &owned
            }
            Err(_) => return found,
        },
    };
    if entries.is_empty() {
        return found;
    }

    let Ok(mut fh) = File::open(path) else {
        return found;
    };

    // Quick probe on first entry to confirm flow JSON CPK.
    let first = &entries[0];
    let probe_len = (first.file_size as usize).min(4096);
    if fh.seek(SeekFrom::Start(first.offset)).is_err() {
        return found;
    }
    let mut probe_buf = vec![0u8; probe_len];
    if fh.read_exact(&mut probe_buf).is_err() {
        return found;
    }
    let Some(probe_dec) = decrypt_wesys_payload(&probe_buf) else {
        return found;
    };
    let head = String::from_utf8_lossy(&probe_dec[..probe_dec.len().min(256)]);
    if !head.contains("\"events\"") {
        return found;
    }

    for e in entries {
        if e.file_size > 256 * 1024 {
            continue;
        }
        if fh.seek(SeekFrom::Start(e.offset)).is_err() {
            continue;
        }
        let mut raw = vec![0u8; e.file_size as usize];
        if fh.read_exact(&mut raw).is_err() {
            continue;
        }
        let Some(dec) = decrypt_wesys_payload(&raw) else {
            continue;
        };
        let text = String::from_utf8_lossy(&dec);
        let mut rest = text.as_ref();
        while let Some(pos) = rest.find("\"to\"") {
            rest = &rest[pos + 4..];
            if let Some(colon) = rest.find(':') {
                let after = rest[colon + 1..].trim_start();
                if let Some(quoted) = after.strip_prefix('"') {
                    if let Some(end_q) = quoted.find('"') {
                        let target = &quoted[..end_q];
                        if !target.is_empty() {
                            found.insert(format!("common/script/flow/{target}.json"));
                        }
                        rest = &quoted[end_q + 1..];
                    }
                }
            }
        }
    }
    found
}

fn scan_flow_json_paths(cpk_path: &Path, entries: &[CpkEntry]) -> Vec<String> {
    let mut found = extract_flow_targets_from_cpk(cpk_path, Some(entries));
    if found.is_empty() {
        return Vec::new();
    }
    if let Some(parent) = cpk_path.parent() {
        let cur_canon = fs::canonicalize(cpk_path).ok();
        for sib_name in ["dt250_console_all.cpk", "dt251_console_all.cpk"] {
            let sib = parent.join(sib_name);
            if sib.is_file() && fs::canonicalize(&sib).ok() != cur_canon {
                found.extend(extract_flow_targets_from_cpk(&sib, None));
            }
        }
    }
    found.into_iter().collect()
}

fn is_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'/' | b'-' | b'+' | b'%')
}

pub fn scan_exe_paths(exe_path: &Path) -> Vec<String> {
    let Ok(meta) = fs::metadata(exe_path) else {
        return Vec::new();
    };
    let key = (exe_path.to_string_lossy().into_owned(), meta.len());
    let cache = EXE_SCAN_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(cached) = guard.get(&key) {
            return cached.clone();
        }
    }

    let Ok(mut fh) = File::open(exe_path) else {
        return Vec::new();
    };
    let mut found: HashSet<String> = HashSet::new();
    let chunk_size = 16 * 1024 * 1024;
    let overlap = 256;
    let mut tail: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; chunk_size];

    loop {
        let Ok(n) = fh.read(&mut chunk) else {
            break;
        };
        if n == 0 {
            break;
        }
        let mut buf = Vec::with_capacity(tail.len() + n);
        buf.extend_from_slice(&tail);
        buf.extend_from_slice(&chunk[..n]);

        // Fast byte scan for ASCII path strings (cpk_dat/, cpk_snd/, dt870/, and slash flow paths).
        let mut i = 0;
        let len = buf.len();
        while i < len {
            if buf[i].is_ascii_alphanumeric() {
                let start = i;
                let mut slashes = 0usize;
                let mut has_dot = false;
                let mut has_pct = false;
                while i < len && is_path_byte(buf[i]) && (i - start) < 160 {
                    if buf[i] == b'/' {
                        slashes += 1;
                    } else if buf[i] == b'.' {
                        has_dot = true;
                    } else if buf[i] == b'%' {
                        has_pct = true;
                    }
                    i += 1;
                }
                if slashes >= 1 && !has_pct {
                    let s = unsafe { std::str::from_utf8_unchecked(&buf[start..i]) };
                    if !s.ends_with('/') {
                        if s.starts_with("cpk_dat/")
                            || s.starts_with("cpk_snd/")
                            || s.starts_with("dt870/")
                        {
                            found.insert(normalize_cpk_path(s));
                        } else if !has_dot && s.len() <= 90 && slashes <= 6 {
                            found.insert(format!("common/script/flow/{s}.json"));
                        }
                    }
                }
            } else {
                i += 1;
            }
        }

        tail = if buf.len() > overlap {
            buf[buf.len() - overlap..].to_vec()
        } else {
            buf
        };
    }

    let result: Vec<String> = found.into_iter().collect();
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, result.clone());
    }
    result
}

pub fn load_dictionary_file(dict_path: &Path) -> Vec<String> {
    let Ok(fh) = File::open(dict_path) else {
        return Vec::new();
    };
    BufReader::new(fh)
        .lines()
        .map_while(Result::ok)
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| normalize_cpk_path(&l))
        .collect()
}

fn build_builtin_candidates() -> Vec<String> {
    let mut out = Vec::with_capacity(600);
    for name in BUILTIN_PESDB_FILES {
        out.push(format!("common/etc/pesdb/{name}"));
    }
    for &p in BUILTIN_STATIC_PATHS {
        out.push(p.to_string());
    }
    for &p in ANIME_EXTRA_PATHS {
        out.push(p.to_string());
    }
    for name in ANIME_TABLE_EXTRA {
        out.push(format!("common/anime/AnimeTable/bin/{name}"));
    }
    for i in 0..32 {
        out.push(format!("common/render/model/bg/goalnet/x_netPat{i:02}.png"));
    }
    for tag in UNIFORM_TAGS {
        for i in 1..=10 {
            out.push(format!("common/etc/uniform/team/referee/referee_{tag}_{i}.bin"));
        }
    }
    for lang in LANG_CODES {
        out.push(format!("common/string/sys_{lang}.str"));
        out.push(format!("{lang}/string/all.str"));
        out.push(format!("{lang}/string/staff_list.str"));
        out.push(format!("{lang}/version/dt510_{lang}_console_all.json"));
        out.push(format!("{lang}/sound/config/Control/tree_control.xml"));
        out.push(format!("common/sound/config/nglist/{lang}_ng_list.xml"));
    }
    for i in 0..100 {
        out.push(format!("common/anime/FoxAnim/Body/body_anime_file{i}.mtar"));
    }
    for i in 0..25 {
        out.push(format!("common/anime/FoxAnim/Face/face_add_anime_file{i}.mtar"));
        out.push(format!("common/anime/FoxAnim/Face/face_base_anime_file{i}.mtar"));
        out.push(format!("common/anime/FoxAnim/Hand/hand_anime_file{i}.mtar"));
        out.push(format!("common/anime/FoxAnim/Eye/eye_anime_file{i}.mtar"));
        out.push(format!("common/anime/Matching/bin/MoveMatching{i}.bin"));
        out.push(format!("common/anime/Matching/bin/dribbleMatching{i}.bin"));
    }
    out
}

fn try_candidates(
    candidates: &[String],
    remaining: &mut HashSet<String>,
    resolved: &mut HashMap<String, String>,
) {
    if remaining.is_empty() || candidates.is_empty() {
        return;
    }
    let hits: Vec<(String, String)> = candidates
        .par_iter()
        .filter_map(|rel| {
            let h = sha256_upper(rel);
            if remaining.contains(&h) {
                Some((h, rel.clone()))
            } else {
                None
            }
        })
        .collect();
    for (h, rel) in hits {
        if remaining.remove(&h) {
            resolved.insert(h, rel);
        }
    }
}

pub fn resolve_hashes(
    target_hashes: &[String],
    exe_path: Option<&Path>,
    dict_path: Option<&Path>,
    cpk_path: Option<&Path>,
    cpk_entries: Option<&[CpkEntry]>,
) -> HashMap<String, String> {
    let mut remaining: HashSet<String> = target_hashes
        .iter()
        .filter(|h| is_hashed_path(h))
        .map(|h| h.to_ascii_lowercase())
        .collect();
    if remaining.is_empty() {
        return HashMap::new();
    }

    let mut resolved = HashMap::new();

    let builtin = build_builtin_candidates();
    try_candidates(&builtin, &mut remaining, &mut resolved);

    if !remaining.is_empty() {
        if let Some(dp) = dict_path {
            let dict = load_dictionary_file(dp);
            try_candidates(&dict, &mut remaining, &mut resolved);
        }
    }

    if !remaining.is_empty() {
        if let (Some(cp), Some(entries)) = (cpk_path, cpk_entries) {
            let flow = scan_flow_json_paths(cp, entries);
            try_candidates(&flow, &mut remaining, &mut resolved);
        }
    }

    if !remaining.is_empty() {
        if let Some(ep) = exe_path {
            let exe_paths = scan_exe_paths(ep);
            try_candidates(&exe_paths, &mut remaining, &mut resolved);
        }
    }

    // Parallel uniform/team template sweep (0..=7000) via rayon (~30ms on 8C/16T).
    if !remaining.is_empty() {
        let rem_snapshot = &remaining;
        let uni_hits: Vec<(String, String)> = (0u32..=7000)
            .into_par_iter()
            .flat_map_iter(|tid| {
                let mut local = Vec::new();
                for tag in UNIFORM_TAGS {
                    for slot in UNIFORM_SLOTS {
                        for suf in [".bin", "_realUni.bin"] {
                            let rel = format!("common/etc/uniform/team/{tid}/{tid}_{tag}_{slot}{suf}");
                            let h = sha256_upper(&rel);
                            if rem_snapshot.contains(&h) {
                                local.push((h, rel));
                            }
                        }
                    }
                }
                local
            })
            .collect();
        for (h, rel) in uni_hits {
            if remaining.remove(&h) {
                resolved.insert(h, rel);
            }
        }
    }

    resolved
}
