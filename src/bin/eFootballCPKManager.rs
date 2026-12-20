//! eFootball CPK Manager — CRI-style desktop GUI (Unpacker & Builder).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use egui_extras::{Column, TableBuilder};
use efootball_cpk_manager::cpk_builder::{build_cpk_with_mode, collect_folder_items, BuildItem};
use efootball_cpk_manager::cpk_index::NameMode;
use efootball_cpk_manager::cpk_unpacker::{
    extract_entries, list_cpk_entries, resolve_cpk_entries, CpkEntry,
};
use efootball_cpk_manager::path_resolver::is_hashed_path;
use efootball_cpk_manager::update_checker::{
    fetch_latest_release, is_newer_version, load_update_state, now_unix_secs, save_update_state,
    should_auto_check, ReleaseInfo, UpdateState,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppMode {
    Empty,
    Cpk,
    Folder,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortCol {
    No,
    Filename,
    Path,
    DataSize,
    OrigSize,
    Ratio,
    LocalPath,
    DateTime,
}

struct DisplayRow {
    idx: usize,
    filename: String,
    path: String,
    data_size: u64,
    orig_size: u64,
    ratio: f64,
    local_path: String,
    datetime: String,
}

enum WorkerEvent {
    CpkLoaded {
        path: PathBuf,
        entries: Vec<CpkEntry>,
        resolved: usize,
        hashed: usize,
    },
    FolderLoaded {
        path: PathBuf,
        items: Vec<BuildItem>,
    },
    Progress {
        pct: f32,
        text: String,
    },
    Done {
        out_dir: PathBuf,
        title: String,
        message: String,
    },
    Error {
        title: String,
        message: String,
    },
    UpdateChecked {
        manual: bool,
        result: Result<ReleaseInfo, String>,
    },
}

struct CpkToolApp {
    mode: AppMode,
    cpk_path: Option<PathBuf>,
    folder_path: Option<PathBuf>,
    entries: Vec<CpkEntry>,
    build_items: Vec<BuildItem>,
    resolved_count: usize,
    hashed_count: usize,
    last_out: Option<PathBuf>,

    source_text: String,
    filter_text: String,
    name_mode: NameMode,
    busy: bool,
    progress: f32,
    status_left: String,

    sort_col: SortCol,
    sort_rev: bool,
    selected: HashSet<usize>,
    cached_rows: Vec<DisplayRow>,
    rows_dirty: bool,

    dialog_modal: Option<(String, String)>,
    about_open: bool,
    recent_items: Vec<PathBuf>,
    update_state: UpdateState,
    available_update: Option<ReleaseInfo>,
    update_modal: Option<ReleaseInfo>,
    update_checking: bool,
    screenshot_out: Option<PathBuf>,
    screenshot_requested: bool,
    screenshot_frames: u32,
    events: Arc<Mutex<Vec<WorkerEvent>>>,
}

impl Default for CpkToolApp {
    fn default() -> Self {
        Self {
            mode: AppMode::Empty,
            cpk_path: None,
            folder_path: None,
            entries: Vec::new(),
            build_items: Vec::new(),
            resolved_count: 0,
            hashed_count: 0,
            last_out: None,
            source_text: String::new(),
            filter_text: String::new(),
            name_mode: NameMode::Auto,
            busy: false,
            progress: 0.0,
            status_left: "Drop a .cpk file (to unpack) or a folder (to build) onto this window."
                .to_string(),
            sort_col: SortCol::No,
            sort_rev: false,
            selected: HashSet::new(),
            cached_rows: Vec::new(),
            rows_dirty: false,
            dialog_modal: None,
            about_open: false,
            recent_items: load_recent_items(),
            update_state: load_update_state(),
            available_update: None,
            update_modal: None,
            update_checking: false,
            screenshot_out: None,
            screenshot_requested: false,
            screenshot_frames: 0,
            events: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

fn write_rgba_png(path: &Path, width: usize, height: usize, rgba: &[u8]) -> std::io::Result<()> {
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;

    fn crc32(data: &[u8]) -> u32 {
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }
    fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(tag);
        out.extend_from_slice(payload);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    let mut raw = Vec::with_capacity(height * (1 + width * 4));
    for y in 0..height {
        raw.push(0); // filter None
        let row = &rgba[y * width * 4..(y + 1) * width * 4];
        raw.extend_from_slice(row);
    }
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(&raw)?;
    let compressed = enc.finish()?;

    let mut png = Vec::with_capacity(compressed.len() + 128);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &compressed);
    push_chunk(&mut png, b"IEND", &[]);
    std::fs::write(path, png)
}

fn recent_file_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|d| d.join("eFootballCPKManager").join("recent.txt"))
}

fn load_recent_items() -> Vec<PathBuf> {
    let Some(path) = recent_file_path() else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .take(10)
        .collect()
}

fn save_recent_items(items: &[PathBuf]) {
    let Some(path) = recent_file_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body: String = items
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("\n");
    let _ = std::fs::write(path, body);
}

fn fmt_num(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn open_in_explorer(dir: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("explorer").arg(dir).spawn();
    }
}

impl CpkToolApp {
    fn with_initial_target(mut self, target: Option<PathBuf>, ctx: &egui::Context) -> Self {
        if let Some(p) = target {
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("cpk"))
                    .unwrap_or(false)
            {
                self.start_load_cpk(p, ctx.clone());
            } else if p.is_dir() {
                self.start_load_folder(p, ctx.clone());
            }
        }
        if should_auto_check(&self.update_state, now_unix_secs()) {
            self.start_update_check(false, ctx.clone());
        }
        self
    }

    fn start_update_check(&mut self, manual: bool, ctx: egui::Context) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        let events = Arc::clone(&self.events);
        thread::spawn(move || {
            let result = fetch_latest_release();
            Self::push_event(
                &events,
                &ctx,
                WorkerEvent::UpdateChecked { manual, result },
            );
        });
    }

    fn push_event(events: &Arc<Mutex<Vec<WorkerEvent>>>, ctx: &egui::Context, ev: WorkerEvent) {
        if let Ok(mut guard) = events.lock() {
            guard.push(ev);
        }
        ctx.request_repaint();
    }

    fn start_load_cpk(&mut self, path: PathBuf, ctx: egui::Context) {
        self.busy = true;
        self.progress = 0.0;
        self.source_text = path.to_string_lossy().into_owned();
        self.status_left = format!(
            "Loading {} and resolving hashed filenames...",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("CPK")
        );
        let events = Arc::clone(&self.events);
        thread::spawn(move || {
            let result = list_cpk_entries(&path).map(|raw| {
                let (resolved_entries, resolved, hashed) =
                    resolve_cpk_entries(raw, Some(&path), None, None);
                (resolved_entries, resolved, hashed)
            });
            match result {
                Ok((entries, resolved, hashed)) => {
                    Self::push_event(
                        &events,
                        &ctx,
                        WorkerEvent::CpkLoaded {
                            path,
                            entries,
                            resolved,
                            hashed,
                        },
                    );
                }
                Err(e) => {
                    Self::push_event(
                        &events,
                        &ctx,
                        WorkerEvent::Error {
                            title: "Error Reading CPK".to_string(),
                            message: e.to_string(),
                        },
                    );
                }
            }
        });
    }

    fn start_load_folder(&mut self, path: PathBuf, ctx: egui::Context) {
        self.busy = true;
        self.progress = 0.0;
        self.source_text = path.to_string_lossy().into_owned();
        self.status_left = format!("Scanning {}...", path.display());
        let events = Arc::clone(&self.events);
        thread::spawn(move || match collect_folder_items(&path) {
            Ok(items) => {
                Self::push_event(
                    &events,
                    &ctx,
                    WorkerEvent::FolderLoaded { path, items },
                );
            }
            Err(e) => {
                Self::push_event(
                    &events,
                    &ctx,
                    WorkerEvent::Error {
                        title: "Error Reading Folder".to_string(),
                        message: e.to_string(),
                    },
                );
            }
        });
    }

    fn start_extract(&mut self, indices: Option<Vec<usize>>, skip_unresolved: bool, ctx: egui::Context) {
        let Some(cpk) = self.cpk_path.clone() else {
            return;
        };
        let mut picker = rfd::FileDialog::new().set_title("Select Output Folder");
        if let Some(parent) = cpk.parent() {
            picker = picker.set_directory(parent);
        }
        let Some(chosen) = picker.pick_folder() else {
            return;
        };
        let out_dir = if cpk.parent() == Some(chosen.as_path()) {
            cpk.with_extension("")
        } else {
            chosen
        };

        let subset: Vec<CpkEntry> = match indices {
            Some(idxs) => idxs
                .into_iter()
                .filter_map(|i| self.entries.get(i).cloned())
                .collect(),
            None => self.entries.clone(),
        };

        self.busy = true;
        self.progress = 0.0;
        self.status_left = format!("Extracting to {}...", out_dir.display());
        let events = Arc::clone(&self.events);

        thread::spawn(move || {
            let res = extract_entries(&cpk, &subset, &out_dir, skip_unresolved, |idx, total, name| {
                let pct = (idx as f32) / (total.max(1) as f32);
                Self::push_event(
                    &events,
                    &ctx,
                    WorkerEvent::Progress {
                        pct,
                        text: format!("[{idx}/{total}] {name}"),
                    },
                );
            });
            match res {
                Ok((count, skipped)) => {
                    let mut msg = format!("Extracted {} file(s) to:\n{}", fmt_num(count as u64), out_dir.display());
                    if skipped > 0 {
                        msg.push_str(&format!("\n(Skipped {} unresolved hashed file(s))", fmt_num(skipped as u64)));
                    }
                    Self::push_event(
                        &events,
                        &ctx,
                        WorkerEvent::Done {
                            out_dir,
                            title: "Extraction Complete".to_string(),
                            message: msg,
                        },
                    );
                }
                Err(e) => {
                    Self::push_event(
                        &events,
                        &ctx,
                        WorkerEvent::Error {
                            title: "Extraction Error".to_string(),
                            message: e.to_string(),
                        },
                    );
                }
            }
        });
    }

    fn start_build(&mut self, ctx: egui::Context) {
        let Some(folder) = self.folder_path.clone() else {
            return;
        };
        let default_name = format!(
            "{}.cpk",
            folder.file_name().and_then(|n| n.to_str()).unwrap_or("output")
        );
        let mut picker = rfd::FileDialog::new()
            .set_title("Build CPK Archive")
            .set_file_name(&default_name)
            .add_filter("CPK Archives", &["cpk"]);
        if let Some(parent) = folder.parent() {
            picker = picker.set_directory(parent);
        }
        let Some(out_path) = picker.save_file() else {
            return;
        };

        let items: Vec<BuildItem> = if self.filter_text.trim().is_empty() {
            self.build_items.clone()
        } else {
            self.cached_rows
                .iter()
                .filter_map(|r| self.build_items.get(r.idx).cloned())
                .collect()
        };
        if items.is_empty() {
            self.dialog_modal = Some((
                "Nothing to Pack".to_string(),
                "No files match the current filter.".to_string(),
            ));
            return;
        }

        let name_mode = self.name_mode;
        self.busy = true;
        self.progress = 0.0;
        self.status_left = format!("Building {}...", out_path.display());
        let events = Arc::clone(&self.events);

        thread::spawn(move || {
            let res = build_cpk_with_mode(&items, &out_path, name_mode, true, |idx, total, name| {
                let pct = (idx as f32) / (total.max(1) as f32);
                Self::push_event(
                    &events,
                    &ctx,
                    WorkerEvent::Progress {
                        pct,
                        text: format!("Packing [{idx}/{total}] {name}"),
                    },
                );
            });
            match res {
                Ok(count) => {
                    let out_dir = out_path
                        .parent()
                        .map(|p| p.to_path_buf())
                        .unwrap_or_else(|| PathBuf::from("."));
                    Self::push_event(
                        &events,
                        &ctx,
                        WorkerEvent::Done {
                            out_dir,
                            title: "Build Complete".to_string(),
                            message: format!(
                                "Built {} ({} file(s)):\n{}",
                                out_path.file_name().and_then(|n| n.to_str()).unwrap_or("CPK"),
                                fmt_num(count as u64),
                                out_path.display()
                            ),
                        },
                    );
                }
                Err(e) => {
                    Self::push_event(
                        &events,
                        &ctx,
                        WorkerEvent::Error {
                            title: "Build Error".to_string(),
                            message: e.to_string(),
                        },
                    );
                }
            }
        });
    }

    fn drain_events(&mut self) {
        let pending: Vec<WorkerEvent> = {
            let Ok(mut guard) = self.events.lock() else {
                return;
            };
            std::mem::take(&mut *guard)
        };
        for ev in pending {
            match ev {
                WorkerEvent::CpkLoaded {
                    path,
                    entries,
                    resolved,
                    hashed,
                } => {
                    self.busy = false;
                    self.progress = 0.0;
                    self.mode = AppMode::Cpk;
                    self.status_left = format!(
                        "CPK File : {}",
                        path.to_string_lossy().replace('\\', "/")
                    );
                    self.cpk_path = Some(path.clone());
                    self.record_recent(&path);
                    self.folder_path = None;
                    self.entries = entries;
                    self.build_items.clear();
                    self.resolved_count = resolved;
                    self.hashed_count = hashed;
                    self.selected.clear();
                    self.sort_col = SortCol::No;
                    self.sort_rev = false;
                    self.rows_dirty = true;
                }
                WorkerEvent::FolderLoaded { path, items } => {
                    self.busy = false;
                    self.progress = 0.0;
                    self.mode = AppMode::Folder;
                    self.status_left = format!(
                        "Base Directory : {}",
                        path.to_string_lossy().replace('\\', "/")
                    );
                    self.folder_path = Some(path.clone());
                    self.record_recent(&path);
                    self.cpk_path = None;
                    self.entries.clear();
                    self.build_items = items;
                    self.resolved_count = 0;
                    self.hashed_count = 0;
                    self.selected.clear();
                    self.sort_col = SortCol::No;
                    self.sort_rev = false;
                    self.rows_dirty = true;
                }
                WorkerEvent::Progress { pct, text } => {
                    self.progress = pct;
                    self.status_left = text;
                }
                WorkerEvent::Done {
                    out_dir,
                    title,
                    message,
                } => {
                    self.busy = false;
                    self.progress = 1.0;
                    self.last_out = Some(out_dir);
                    self.status_left = message.replace('\n', " ");
                    self.dialog_modal = Some((title, message));
                }
                WorkerEvent::Error { title, message } => {
                    self.busy = false;
                    self.progress = 0.0;
                    self.status_left = format!("{title}: {message}");
                    self.dialog_modal = Some((title, message));
                }
                WorkerEvent::UpdateChecked { manual, result } => {
                    self.update_checking = false;
                    match result {
                        Ok(info) => {
                            self.update_state.last_checked_unix = now_unix_secs();
                            save_update_state(&self.update_state);
                            if is_newer_version(env!("CARGO_PKG_VERSION"), &info.tag_name) {
                                let skipped = self.update_state.skipped_version.as_deref()
                                    == Some(info.tag_name.as_str());
                                if manual {
                                    self.available_update = Some(info.clone());
                                    self.update_modal = Some(info);
                                } else if !skipped {
                                    self.available_update = Some(info);
                                }
                            } else if manual {
                                self.dialog_modal = Some((
                                    "Up to Date".to_string(),
                                    format!(
                                        "You are running the latest version (v{}).",
                                        env!("CARGO_PKG_VERSION")
                                    ),
                                ));
                            }
                        }
                        Err(err) => {
                            if manual {
                                self.dialog_modal = Some(("Update Check Failed".to_string(), err));
                            }
                        }
                    }
                }
            }
        }
    }

    fn rebuild_rows(&mut self) {
        let q = self.filter_text.trim().to_ascii_lowercase();
        let mut rows: Vec<DisplayRow> = match self.mode {
            AppMode::Cpk => self
                .entries
                .iter()
                .enumerate()
                .filter_map(|(idx, e)| {
                    let local_path = format!("/{}", e.raw_path);
                    if !q.is_empty()
                        && !e.rel_path.to_ascii_lowercase().contains(&q)
                        && !local_path.to_ascii_lowercase().contains(&q)
                    {
                        return None;
                    }
                    let filename = e
                        .rel_path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&e.rel_path)
                        .to_string();
                    let ratio = if e.extract_size > 0 {
                        (e.file_size as f64) / (e.extract_size as f64) * 100.0
                    } else {
                        100.0
                    };
                    Some(DisplayRow {
                        idx,
                        filename,
                        path: e.rel_path.clone(),
                        data_size: e.file_size,
                        orig_size: e.extract_size,
                        ratio,
                        local_path,
                        datetime: e.update_datetime.clone(),
                    })
                })
                .collect(),
            AppMode::Folder => self
                .build_items
                .iter()
                .enumerate()
                .filter_map(|(idx, it)| {
                    let local_path = it.src_path.to_string_lossy().replace('\\', "/");
                    if !q.is_empty()
                        && !it.rel_path.to_ascii_lowercase().contains(&q)
                        && !local_path.to_ascii_lowercase().contains(&q)
                    {
                        return None;
                    }
                    let filename = it
                        .rel_path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&it.rel_path)
                        .to_string();
                    Some(DisplayRow {
                        idx,
                        filename,
                        path: it.rel_path.clone(),
                        data_size: it.size,
                        orig_size: it.size,
                        ratio: 100.0,
                        local_path,
                        datetime: it.update_datetime.clone(),
                    })
                })
                .collect(),
            AppMode::Empty => Vec::new(),
        };

        rows.sort_by(|a, b| {
            let ord = match self.sort_col {
                SortCol::No => a.idx.cmp(&b.idx),
                SortCol::Filename => a.filename.to_ascii_lowercase().cmp(&b.filename.to_ascii_lowercase()),
                SortCol::Path => a.path.to_ascii_lowercase().cmp(&b.path.to_ascii_lowercase()),
                SortCol::DataSize => a.data_size.cmp(&b.data_size),
                SortCol::OrigSize => a.orig_size.cmp(&b.orig_size),
                SortCol::Ratio => a.ratio.total_cmp(&b.ratio),
                SortCol::LocalPath => a.local_path.to_ascii_lowercase().cmp(&b.local_path.to_ascii_lowercase()),
                SortCol::DateTime => a.datetime.cmp(&b.datetime),
            };
            if self.sort_rev {
                ord.reverse()
            } else {
                ord
            }
        });

        self.cached_rows = rows;
        self.rows_dirty = false;
    }

    fn toggle_sort(&mut self, col: SortCol) {
        if self.sort_col == col {
            self.sort_rev = !self.sort_rev;
        } else {
            self.sort_col = col;
            self.sort_rev = false;
        }
        self.rows_dirty = true;
    }

    fn show_info_dialog(&mut self) {
        match self.mode {
            AppMode::Cpk => {
                if let Some(p) = &self.cpk_path {
                    let total_data: u64 = self.entries.iter().map(|e| e.file_size).sum();
                    let total_orig: u64 = self.entries.iter().map(|e| e.extract_size).sum();
                    let unresolved = self
                        .entries
                        .iter()
                        .filter(|e| is_hashed_path(&e.rel_path))
                        .count();
                    let archive_size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                    let mut lines = vec![
                        format!("Archive: {}", p.file_name().and_then(|n| n.to_str()).unwrap_or("")),
                        format!("Location: {}", p.parent().map(|d| d.display().to_string()).unwrap_or_default()),
                        format!("Archive Size: {} bytes", fmt_num(archive_size)),
                        format!("Files: {}", fmt_num(self.entries.len() as u64)),
                        format!("Packed Data Size: {} bytes", fmt_num(total_data)),
                        format!("Extracted Size: {} bytes", fmt_num(total_orig)),
                    ];
                    if self.hashed_count > 0 {
                        lines.push(format!(
                            "Restored Filenames: {} / {} ({} unresolved)",
                            fmt_num(self.resolved_count as u64),
                            fmt_num(self.hashed_count as u64),
                            fmt_num(unresolved as u64)
                        ));
                    }
                    self.dialog_modal = Some(("CPK Info".to_string(), lines.join("\n")));
                }
            }
            AppMode::Folder => {
                if let Some(p) = &self.folder_path {
                    let total_size: u64 = self.build_items.iter().map(|it| it.size).sum();
                    let msg = format!(
                        "Base Directory: {}\nFiles: {}\nTotal Size: {} bytes\nOutput Format: Encrypted @UTF, Uncompressed, 2048-byte aligned",
                        p.display(),
                        fmt_num(self.build_items.len() as u64),
                        fmt_num(total_size)
                    );
                    self.dialog_modal = Some(("Folder Info".to_string(), msg));
                }
            }
            AppMode::Empty => {}
        }
    }

    fn status_right_text(&self) -> String {
        let total = match self.mode {
            AppMode::Cpk => self.entries.len(),
            AppMode::Folder => self.build_items.len(),
            AppMode::Empty => return "0 file(s)".to_string(),
        };
        let shown = self.cached_rows.len();
        let mut s = if !self.filter_text.trim().is_empty() {
            format!("{} / {} file(s)", fmt_num(shown as u64), fmt_num(total as u64))
        } else {
            format!("{} file(s)", fmt_num(total as u64))
        };
        if self.mode == AppMode::Cpk && self.hashed_count > 0 {
            s.push_str(&format!(
                "  ({}/{} restored)",
                fmt_num(self.resolved_count as u64),
                fmt_num(self.hashed_count as u64)
            ));
        } else if self.mode == AppMode::Folder {
            s.push_str(" ready to build");
        }
        s
    }

    fn record_recent(&mut self, path: &Path) {
        let canon = path.to_path_buf();
        self.recent_items.retain(|p| p != &canon);
        self.recent_items.insert(0, canon);
        self.recent_items.truncate(10);
        save_recent_items(&self.recent_items);
    }

    fn open_cpk_dialog(&mut self, ctx: &egui::Context) {
        if let Some(p) = rfd::FileDialog::new()
            .set_title("Open CPK Archive")
            .add_filter("CPK Archives", &["cpk"])
            .pick_file()
        {
            self.start_load_cpk(p, ctx.clone());
        }
    }

    fn open_folder_dialog(&mut self, ctx: &egui::Context) {
        if let Some(p) = rfd::FileDialog::new()
            .set_title("Select Base Folder to Pack into CPK")
            .pick_folder()
        {
            self.start_load_folder(p, ctx.clone());
        }
    }

    fn extract_selected(&mut self, ctx: &egui::Context) {
        let idxs: Vec<usize> = self.selected.iter().copied().collect();
        if !idxs.is_empty() {
            self.start_extract(Some(idxs), false, ctx.clone());
        }
    }

    fn extract_all(&mut self, ctx: &egui::Context) {
        let target = if self.filter_text.trim().is_empty() {
            None
        } else {
            Some(self.cached_rows.iter().map(|r| r.idx).collect())
        };
        self.start_extract(target, false, ctx.clone());
    }
}

fn menu_shortcut_button(ui: &mut egui::Ui, enabled: bool, label: &str, shortcut: &str) -> bool {
    ui.add_enabled(
        enabled,
        egui::Button::new(label).shortcut_text(shortcut),
    )
    .clicked()
}

impl eframe::App for CpkToolApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let is_dark = ctx.theme() == egui::Theme::Dark;

        self.drain_events();
        if self.rows_dirty {
            self.rebuild_rows();
        }

        // Handle drag-and-drop onto the window.
        if !self.busy {
            let dropped: Vec<PathBuf> = ctx.input(|i| {
                i.raw
                    .dropped_files
                    .iter()
                    .map(|f| f.path().to_path_buf())
                    .collect()
            });
            if let Some(p) = dropped.into_iter().next() {
                if p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("cpk"))
                        .unwrap_or(false)
                {
                    self.start_load_cpk(p, ctx.clone());
                } else if p.is_dir() {
                    self.start_load_folder(p, ctx.clone());
                } else {
                    self.dialog_modal = Some((
                        "Invalid Drop".to_string(),
                        "Drop a .cpk archive file or a folder.".to_string(),
                    ));
                }
            }
        }

        let in_cpk = self.mode == AppMode::Cpk && !self.entries.is_empty() && !self.busy;
        let in_dir = self.mode == AppMode::Folder && !self.build_items.is_empty() && !self.busy;
        let has_sel = in_cpk && !self.selected.is_empty();

        // Keyboard shortcuts when no modal is open
        if !self.busy && self.dialog_modal.is_none() && !self.about_open && self.update_modal.is_none() {
            let (open_cpk_k, open_dir_k, ext_sel_k, ext_all_k, build_k) = ctx.input(|i| {
                let ctrl = i.modifiers.ctrl || i.modifiers.command;
                let shift = i.modifiers.shift;
                (
                    ctrl && !shift && i.key_pressed(egui::Key::O),
                    ctrl && shift && i.key_pressed(egui::Key::O),
                    ctrl && !shift && i.key_pressed(egui::Key::E),
                    ctrl && shift && i.key_pressed(egui::Key::E),
                    ctrl && !shift && i.key_pressed(egui::Key::B),
                )
            });
            if open_cpk_k {
                self.open_cpk_dialog(&ctx);
            } else if open_dir_k {
                self.open_folder_dialog(&ctx);
            } else if ext_sel_k && has_sel {
                self.extract_selected(&ctx);
            } else if ext_all_k && in_cpk {
                self.extract_all(&ctx);
            } else if build_k && in_dir {
                self.start_build(ctx.clone());
            }
        }

        // Menu bar
        let mut recent_to_open: Option<PathBuf> = None;
        let mut clear_recent = false;
        egui::Panel::top("menu_bar").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    ui.set_min_width(230.0);
                    if menu_shortcut_button(ui, !self.busy, "Open CPK...", "Ctrl+O") {
                        ui.close();
                        self.open_cpk_dialog(&ctx);
                    }
                    if menu_shortcut_button(ui, !self.busy, "Open Folder to Pack...", "Ctrl+Shift+O") {
                        ui.close();
                        self.open_folder_dialog(&ctx);
                    }
                    ui.separator();
                    if menu_shortcut_button(ui, has_sel, "Extract Selected...", "Ctrl+E") {
                        ui.close();
                        self.extract_selected(&ctx);
                    }
                    if menu_shortcut_button(ui, in_cpk, "Extract All...", "Ctrl+Shift+E") {
                        ui.close();
                        self.extract_all(&ctx);
                    }
                    if menu_shortcut_button(ui, in_dir, "Build CPK...", "Ctrl+B") {
                        ui.close();
                        self.start_build(ctx.clone());
                    }
                    ui.separator();
                    ui.menu_button("Recent Files", |ui| {
                        ui.set_min_width(260.0);
                        if self.recent_items.is_empty() {
                            ui.add_enabled(false, egui::Button::new("(Empty)"));
                        } else {
                            for p in &self.recent_items {
                                let label = p.to_string_lossy().replace('\\', "/");
                                if ui.add_enabled(!self.busy, egui::Button::new(label)).clicked() {
                                    recent_to_open = Some(p.clone());
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if ui.button("Clear Recent").clicked() {
                                clear_recent = true;
                                ui.close();
                            }
                        }
                    });
                    ui.separator();
                    if menu_shortcut_button(ui, true, "Exit", "Alt+F4") {
                        ui.close();
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });

                ui.menu_button("View", |ui| {
                    ui.set_min_width(150.0);
                    if ui.selectable_label(is_dark, "Dark Mode").clicked() {
                        self.update_state.theme = "dark".to_string();
                        save_update_state(&self.update_state);
                        ctx.set_theme(egui::ThemePreference::Dark);
                        ui.close();
                    }
                    if ui.selectable_label(!is_dark, "Light Mode").clicked() {
                        self.update_state.theme = "light".to_string();
                        save_update_state(&self.update_state);
                        ctx.set_theme(egui::ThemePreference::Light);
                        ui.close();
                    }
                });

                ui.menu_button("Help", |ui| {
                    ui.set_min_width(220.0);
                    let check_label = if self.update_checking {
                        "Checking for Updates..."
                    } else {
                        "Check for Updates..."
                    };
                    if ui
                        .add_enabled(!self.update_checking, egui::Button::new(check_label))
                        .clicked()
                    {
                        ui.close();
                        self.start_update_check(true, ctx.clone());
                    }
                    if ui
                        .checkbox(
                            &mut self.update_state.auto_check,
                            "Check for Updates Automatically",
                        )
                        .changed()
                    {
                        save_update_state(&self.update_state);
                    }
                    ui.separator();
                    if ui.button("About...").clicked() {
                        ui.close();
                        self.about_open = true;
                    }
                });

                if let Some(info) = self.available_update.clone() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn = egui::Button::new(
                            egui::RichText::new(format!("Update available: {}", info.tag_name))
                                .size(12.0)
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(38, 79, 120));
                        if ui.add(btn).clicked() {
                            self.update_modal = Some(info);
                        }
                    });
                }
            });
        });

        if clear_recent {
            self.recent_items.clear();
            save_recent_items(&self.recent_items);
        }
        if let Some(p) = recent_to_open {
            if p.is_file() {
                self.start_load_cpk(p, ctx.clone());
            } else if p.is_dir() {
                self.start_load_folder(p, ctx.clone());
            } else {
                self.dialog_modal = Some((
                    "Path Not Found".to_string(),
                    format!("No longer exists:\n{}", p.display()),
                ));
            }
        }

        // Top toolbar
        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Source");
                let avail = (ui.available_width() - 360.0).max(160.0);
                ui.add_sized(
                    [avail, 22.0],
                    egui::TextEdit::singleline(&mut self.source_text).interactive(false),
                );
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Open CPK..."))
                    .clicked()
                {
                    self.open_cpk_dialog(&ctx);
                }
                if ui
                    .add_enabled(!self.busy, egui::Button::new("Open Folder..."))
                    .clicked()
                {
                    self.open_folder_dialog(&ctx);
                }
                ui.separator();
                ui.label("Filter");
                let resp = ui.add_sized(
                    [150.0, 22.0],
                    egui::TextEdit::singleline(&mut self.filter_text).hint_text("Search..."),
                );
                if resp.changed() {
                    self.rows_dirty = true;
                }
            });
            ui.add_space(4.0);
        });

        // Bottom status + action bar
        egui::Panel::bottom("bottom_bar").show(ui, |ui| {
            ui.add_space(4.0);
            let pb = egui::ProgressBar::new(self.progress).desired_height(10.0);
            ui.add(if self.busy && self.progress == 0.0 {
                pb.animate(true)
            } else {
                pb
            });
            ui.add_space(6.0);

            let in_cpk = self.mode == AppMode::Cpk && !self.entries.is_empty() && !self.busy;
            let in_dir = self.mode == AppMode::Folder && !self.build_items.is_empty() && !self.busy;
            let has_sel = in_cpk && !self.selected.is_empty();
            let has_out = self
                .last_out
                .as_ref()
                .map(|p| p.exists())
                .unwrap_or(false)
                && !self.busy;

            ui.horizontal(|ui| {
                if ui
                    .add_enabled(in_cpk || in_dir, egui::Button::new("Show Info..."))
                    .clicked()
                {
                    self.show_info_dialog();
                }
                if ui
                    .add_enabled(has_sel, egui::Button::new("Extract Selected..."))
                    .clicked()
                {
                    let idxs: Vec<usize> = self.selected.iter().copied().collect();
                    self.start_extract(Some(idxs), false, ctx.clone());
                }
                if ui
                    .add_enabled(has_out, egui::Button::new("Open Output"))
                    .clicked()
                {
                    if let Some(out) = &self.last_out {
                        open_in_explorer(out);
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(in_dir, egui::Button::new(egui::RichText::new("Build CPK...").strong()))
                        .clicked()
                    {
                        self.start_build(ctx.clone());
                    }
                    ui.add_enabled_ui(in_dir, |ui| {
                        egui::ComboBox::from_id_salt("name_mode")
                            .selected_text(self.name_mode.label())
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.name_mode, NameMode::Auto, NameMode::Auto.label());
                                ui.selectable_value(
                                    &mut self.name_mode,
                                    NameMode::HashAll,
                                    NameMode::HashAll.label(),
                                );
                                ui.selectable_value(&mut self.name_mode, NameMode::Plain, NameMode::Plain.label());
                            });
                    });
                    ui.add_space(6.0);
                    if ui
                        .add_enabled(in_cpk, egui::Button::new(egui::RichText::new("Extract All...").strong()))
                        .clicked()
                    {
                        let target = if self.filter_text.trim().is_empty() {
                            None
                        } else {
                            Some(self.cached_rows.iter().map(|r| r.idx).collect())
                        };
                        self.start_extract(target, false, ctx.clone());
                    }
                });
            });

            ui.separator();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&self.status_left).size(11.5));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(self.status_right_text()).size(11.5));
                });
            });
            ui.add_space(2.0);
        });

        // Main table
        let mut ctx_extract_sel = false;
        let mut ctx_copy_path: Option<String> = None;

        let hdr_text_color = if is_dark {
            egui::Color32::from_rgb(235, 235, 235)
        } else {
            egui::Color32::BLACK
        };
        let hdr_hover_color = if is_dark {
            egui::Color32::from_rgb(52, 56, 62)
        } else {
            egui::Color32::from_rgb(225, 234, 245)
        };

        egui::CentralPanel::default().show(ui, |ui| {
            let mut sort_clicked: Option<SortCol> = None;
            let ctrl_down = ctx.input(|i| i.modifiers.ctrl || i.modifiers.command);

            TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(52.0).at_least(40.0))
                .column(Column::initial(180.0).at_least(80.0))
                .column(Column::initial(300.0).at_least(120.0))
                .column(Column::initial(84.0).at_least(60.0))
                .column(Column::initial(88.0).at_least(60.0))
                .column(Column::initial(58.0).at_least(44.0))
                .column(Column::initial(220.0).at_least(80.0))
                .column(Column::remainder().at_least(128.0))
                .sense(egui::Sense::click())
                .header(22.0, |mut header| {
                    let cols = [
                        (SortCol::No, "No."),
                        (SortCol::Filename, "Filename"),
                        (SortCol::Path, "Content File Path"),
                        (SortCol::DataSize, "Data Size"),
                        (SortCol::OrigSize, "Original Size"),
                        (SortCol::Ratio, "%"),
                        (SortCol::LocalPath, "Local Path"),
                        (SortCol::DateTime, "DateTime"),
                    ];
                    for (col_id, label) in cols {
                        header.col(|ui| {
                            let is_sorted = self.sort_col == col_id;
                            let text_w = ui.fonts_mut(|f| {
                                f.layout_no_wrap(
                                    label.to_string(),
                                    egui::FontId::new(13.0, egui::FontFamily::Proportional),
                                    hdr_text_color,
                                )
                                .size()
                                .x
                            });
                            let desired = egui::vec2(
                                (text_w + if is_sorted { 18.0 } else { 8.0 }).max(ui.available_width()),
                                20.0,
                            );
                            let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(rect, 2.0, hdr_hover_color);
                            }
                            let text_pos = egui::pos2(rect.left() + 4.0, rect.center().y);
                            ui.painter().text(
                                text_pos,
                                egui::Align2::LEFT_CENTER,
                                label,
                                egui::FontId::new(13.0, egui::FontFamily::Proportional),
                                hdr_text_color,
                            );
                            if is_sorted {
                                let cx = text_pos.x + text_w + 8.0;
                                let cy = rect.center().y;
                                let pts = if self.sort_rev {
                                    vec![
                                        egui::pos2(cx - 3.5, cy - 2.0),
                                        egui::pos2(cx + 3.5, cy - 2.0),
                                        egui::pos2(cx, cy + 2.5),
                                    ]
                                } else {
                                    vec![
                                        egui::pos2(cx, cy - 2.5),
                                        egui::pos2(cx + 3.5, cy + 2.0),
                                        egui::pos2(cx - 3.5, cy + 2.0),
                                    ]
                                };
                                ui.painter().add(egui::Shape::convex_polygon(
                                    pts,
                                    hdr_text_color,
                                    egui::Stroke::NONE,
                                ));
                            }
                            if resp.clicked() {
                                sort_clicked = Some(col_id);
                            }
                        });
                    }
                })
                .body(|body| {
                    body.rows(20.0, self.cached_rows.len(), |mut row| {
                        let r = &self.cached_rows[row.index()];
                        let orig_idx = r.idx;
                        let is_sel = self.selected.contains(&orig_idx);
                        row.set_selected(is_sel);

                        row.col(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(orig_idx.to_string());
                            });
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(&r.filename).truncate());
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(&r.path).truncate());
                        });
                        row.col(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(fmt_num(r.data_size));
                            });
                        });
                        row.col(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(fmt_num(r.orig_size));
                            });
                        });
                        row.col(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(format!("{:.2}", r.ratio));
                            });
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(&r.local_path).truncate());
                        });
                        row.col(|ui| {
                            ui.label(&r.datetime);
                        });

                        let resp = row.response();
                        if resp.clicked() {
                            if ctrl_down {
                                if is_sel {
                                    self.selected.remove(&orig_idx);
                                } else {
                                    self.selected.insert(orig_idx);
                                }
                            } else {
                                self.selected.clear();
                                self.selected.insert(orig_idx);
                            }
                        }
                        resp.context_menu(|ui| {
                            if self.mode == AppMode::Cpk && ui.button("Extract Selected...").clicked() {
                                if !self.selected.contains(&orig_idx) {
                                    self.selected.clear();
                                    self.selected.insert(orig_idx);
                                }
                                ctx_extract_sel = true;
                                ui.close();
                            }
                            if ui.button("Copy Path").clicked() {
                                ctx_copy_path = Some(r.path.clone());
                                ui.close();
                            }
                        });
                    });
                });

            if let Some(c) = sort_clicked {
                self.toggle_sort(c);
            }
        });

        if ctx_extract_sel {
            let idxs: Vec<usize> = self.selected.iter().copied().collect();
            self.start_extract(Some(idxs), false, ctx.clone());
        }
        if let Some(p) = ctx_copy_path {
            ctx.copy_text(p);
        }

        let modal_fill = if is_dark {
            egui::Color32::from_rgb(37, 37, 38)
        } else {
            egui::Color32::WHITE
        };
        let modal_stroke = if is_dark {
            egui::Color32::from_rgb(72, 72, 78)
        } else {
            egui::Color32::from_rgb(180, 184, 190)
        };
        let modal_text = if is_dark {
            egui::Color32::from_rgb(235, 235, 235)
        } else {
            egui::Color32::BLACK
        };
        let modal_subtext = if is_dark {
            egui::Color32::from_rgb(195, 195, 195)
        } else {
            egui::Color32::from_rgb(60, 60, 65)
        };
        let cur_style = ctx.style_of(ctx.theme());

        // Hover drop overlay
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering_files && !self.busy {
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("drop_overlay"),
            ));
            let screen = ctx.content_rect();
            painter.rect_filled(
                screen,
                0.0,
                if is_dark {
                    egui::Color32::from_rgba_unmultiplied(38, 79, 120, 75)
                } else {
                    egui::Color32::from_rgba_unmultiplied(30, 90, 180, 45)
                },
            );
            painter.text(
                screen.center(),
                egui::Align2::CENTER_CENTER,
                "Drop .cpk file (unpack) or folder (build CPK)",
                egui::FontId::proportional(20.0),
                if is_dark {
                    egui::Color32::from_rgb(235, 245, 255)
                } else {
                    egui::Color32::from_rgb(15, 45, 100)
                },
            );
        }

        // Info / completion modal dialog
        if let Some((title, msg)) = self.dialog_modal.clone() {
            let enter_or_esc = ctx.input(|i| {
                i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter)
            });

            egui::Area::new(egui::Id::unique("modal_backdrop"))
                .order(egui::Order::Middle)
                .fixed_pos(egui::Pos2::ZERO)
                .interactable(true)
                .show(&ctx, |ui| {
                    let screen = ctx.content_rect();
                    ui.allocate_rect(screen, egui::Sense::click());
                    ui.painter().rect_filled(
                        screen,
                        0.0,
                        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 85),
                    );
                });

            let mut open = true;
            egui::Window::new(egui::RichText::new(title).strong().color(modal_text))
                .order(egui::Order::Foreground)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .frame(
                    egui::Frame::window(&cur_style)
                        .inner_margin(egui::Margin::same(16))
                        .corner_radius(6.0)
                        .fill(modal_fill)
                        .stroke(egui::Stroke::new(1.0_f32, modal_stroke)),
                )
                .open(&mut open)
                .show(&ctx, |ui| {
                    ui.set_width(440.0);
                    ui.add(
                        egui::Label::new(egui::RichText::new(msg).size(13.0).color(modal_text))
                            .wrap(),
                    );
                    ui.add_space(14.0);
                    ui.separator();
                    ui.add_space(8.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_sized(
                                [88.0, 26.0],
                                egui::Button::new(egui::RichText::new("OK").color(modal_text)),
                            )
                            .clicked()
                        {
                            self.dialog_modal = None;
                        }
                    });
                });
            if !open || enter_or_esc {
                self.dialog_modal = None;
            }
        }

        // About modal dialog
        if self.about_open {
            let enter_or_esc = ctx.input(|i| {
                i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter)
            });

            egui::Area::new(egui::Id::unique("about_backdrop"))
                .order(egui::Order::Middle)
                .fixed_pos(egui::Pos2::ZERO)
                .interactable(true)
                .show(&ctx, |ui| {
                    let screen = ctx.content_rect();
                    ui.allocate_rect(screen, egui::Sense::click());
                    ui.painter().rect_filled(
                        screen,
                        0.0,
                        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 85),
                    );
                });

            let mut open = true;
            egui::Window::new(
                egui::RichText::new("About eFootball CPK Manager")
                    .strong()
                    .color(modal_text),
            )
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(
                egui::Frame::window(&cur_style)
                    .inner_margin(egui::Margin::same(18))
                    .corner_radius(6.0)
                    .fill(modal_fill)
                    .stroke(egui::Stroke::new(1.0_f32, modal_stroke)),
            )
            .open(&mut open)
            .show(&ctx, |ui| {
                ui.set_width(430.0);
                ui.label(
                    egui::RichText::new(format!(
                        "eFootball CPK Manager v{}",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .size(16.0)
                    .strong()
                    .color(modal_text),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(
                        "Standalone CriWare CPK browser, unpacker, and builder for eFootball with automatic SHA-256 filename restoration.",
                    )
                    .size(13.0)
                    .color(modal_text),
                );
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("Made by Welson Liong")
                        .size(13.0)
                        .strong()
                        .color(modal_text),
                );
                ui.label(
                    egui::RichText::new("Licensed under GNU GPL v3.0")
                        .size(12.0)
                        .color(modal_subtext),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label("GitHub:");
                    ui.hyperlink_to(
                        "WelsonLiong/eFootball-CPK-Manager",
                        "https://github.com/WelsonLiong/eFootball-CPK-Manager",
                    );
                });
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new(
                        "If this program helped you, you can support me here:",
                    )
                    .size(13.0)
                    .color(modal_text),
                );
                ui.hyperlink_to(
                    "https://ko-fi.com/welsonliong",
                    "https://ko-fi.com/welsonliong",
                );
                ui.add_space(14.0);
                ui.separator();
                ui.add_space(8.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_sized(
                            [88.0, 26.0],
                            egui::Button::new(egui::RichText::new("OK").color(modal_text)),
                        )
                        .clicked()
                    {
                        self.about_open = false;
                    }
                });
            });
            if !open || enter_or_esc {
                self.about_open = false;
            }
        }

        // Update available modal dialog
        if let Some(info) = self.update_modal.clone() {
            let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));

            egui::Area::new(egui::Id::unique("update_backdrop"))
                .order(egui::Order::Middle)
                .fixed_pos(egui::Pos2::ZERO)
                .interactable(true)
                .show(&ctx, |ui| {
                    let screen = ctx.content_rect();
                    ui.allocate_rect(screen, egui::Sense::click());
                    ui.painter().rect_filled(
                        screen,
                        0.0,
                        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 85),
                    );
                });

            let mut open = true;
            let mut close_modal = false;
            egui::Window::new(
                egui::RichText::new("Update Available")
                    .strong()
                    .color(modal_text),
            )
            .order(egui::Order::Foreground)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(
                egui::Frame::window(&cur_style)
                    .inner_margin(egui::Margin::same(18))
                    .corner_radius(6.0)
                    .fill(modal_fill)
                    .stroke(egui::Stroke::new(1.0_f32, modal_stroke)),
            )
            .open(&mut open)
            .show(&ctx, |ui| {
                ui.set_width(460.0);
                ui.label(
                    egui::RichText::new(format!(
                        "A new version of eFootball CPK Manager is available: {}",
                        info.tag_name
                    ))
                    .size(14.5)
                    .strong()
                    .color(modal_text),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Current version: v{}",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .size(12.5)
                    .color(modal_subtext),
                );
                if !info.body.trim().is_empty() {
                    ui.add_space(10.0);
                    let notes_bg = if is_dark {
                        egui::Color32::from_rgb(26, 26, 28)
                    } else {
                        egui::Color32::from_rgb(244, 246, 249)
                    };
                    egui::Frame::new()
                        .fill(notes_bg)
                        .stroke(egui::Stroke::new(1.0_f32, modal_stroke))
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(160.0)
                                .show(ui, |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(info.body.trim())
                                                .size(12.5)
                                                .color(modal_text),
                                        )
                                        .wrap(),
                                    );
                                });
                        });
                }
                ui.add_space(14.0);
                ui.separator();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Skip This Version").clicked() {
                        self.update_state.skipped_version = Some(info.tag_name.clone());
                        save_update_state(&self.update_state);
                        self.available_update = None;
                        close_modal = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let dl_btn = egui::Button::new(
                            egui::RichText::new("Open Release Page")
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(38, 79, 120));
                        if ui.add_sized([140.0, 26.0], dl_btn).clicked() {
                            ctx.open_url(egui::OpenUrl::new_tab(&info.html_url));
                            close_modal = true;
                        }
                        if ui.add_sized([76.0, 26.0], egui::Button::new("Close")).clicked() {
                            close_modal = true;
                        }
                    });
                });
            });
            if !open || esc || close_modal {
                self.update_modal = None;
            }
        }

        // Optional automated screenshot capture (--screenshot <path.png>)
        if let Some(out_path) = self.screenshot_out.clone() {
            if !self.busy {
                self.screenshot_frames += 1;
                if self.screenshot_frames >= 6 && !self.screenshot_requested {
                    self.screenshot_requested = true;
                    self.screenshot_out = None;
                    let ctx_close = ctx.clone();
                    ctx.request_screenshot(move |img| {
                        let [w, h] = img.resolution();
                        let mut rgba = Vec::with_capacity(w * h * 4);
                        for px in img.pixels() {
                            rgba.extend_from_slice(&px.to_array());
                        }
                        let _ = write_rgba_png(&out_path, w, h, &rgba);
                        ctx_close.send_viewport_cmd(egui::ViewportCommand::Close);
                        ctx_close.request_repaint();
                    });
                }
                ctx.request_repaint();
            }
        }
    }
}

fn configure_ui(ctx: &egui::Context, start_light: bool) {
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts.font_data.insert(
            "segoe_ui".to_owned(),
            egui::FontData::from_owned(bytes).into(),
        );
        if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
            fam.insert(0, "segoe_ui".to_owned());
        }
    }
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\consola.ttf") {
        fonts.font_data.insert(
            "consolas".to_owned(),
            egui::FontData::from_owned(bytes).into(),
        );
        if let Some(fam) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
            fam.insert(0, "consolas".to_owned());
        }
    }
    ctx.set_fonts(fonts);

    let text_light = egui::Color32::from_rgb(232, 232, 232);
    let mut dark = egui::Visuals::dark();
    dark.panel_fill = egui::Color32::from_rgb(30, 30, 30);
    dark.window_fill = egui::Color32::from_rgb(37, 37, 38);
    dark.extreme_bg_color = egui::Color32::from_rgb(24, 24, 24);
    dark.faint_bg_color = egui::Color32::from_rgb(36, 36, 38);
    dark.widgets.noninteractive.fg_stroke.color = text_light;
    dark.widgets.inactive.fg_stroke.color = text_light;
    dark.widgets.hovered.fg_stroke.color = egui::Color32::WHITE;
    dark.widgets.active.fg_stroke.color = egui::Color32::WHITE;
    dark.selection.bg_fill = egui::Color32::from_rgb(38, 79, 120);
    dark.selection.stroke = egui::Stroke::new(1.0_f32, egui::Color32::WHITE);
    ctx.set_visuals_of(egui::Theme::Dark, dark);

    let mut light = egui::Visuals::light();
    light.panel_fill = egui::Color32::from_rgb(245, 245, 247);
    light.window_fill = egui::Color32::WHITE;
    light.extreme_bg_color = egui::Color32::WHITE;
    light.faint_bg_color = egui::Color32::from_rgb(244, 246, 249);
    light.widgets.noninteractive.fg_stroke.color = egui::Color32::BLACK;
    light.widgets.inactive.fg_stroke.color = egui::Color32::BLACK;
    light.widgets.hovered.fg_stroke.color = egui::Color32::BLACK;
    light.widgets.active.fg_stroke.color = egui::Color32::BLACK;
    light.selection.bg_fill = egui::Color32::from_rgb(204, 228, 247);
    light.selection.stroke = egui::Stroke::new(1.0_f32, egui::Color32::BLACK);
    ctx.set_visuals_of(egui::Theme::Light, light);

    ctx.set_theme(if start_light {
        egui::ThemePreference::Light
    } else {
        egui::ThemePreference::Dark
    });

    ctx.all_styles_mut(|style| {
        style.interaction.selectable_labels = false;
        style.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::new(13.0, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::new(13.0, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::new(11.5, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::new(15.0, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Monospace,
            egui::FontId::new(12.5, egui::FontFamily::Monospace),
        );
    });
}

fn main() -> eframe::Result<()> {
    let mut initial: Option<PathBuf> = None;
    let mut cli_theme: Option<bool> = None;
    let mut screenshot_out: Option<PathBuf> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--light" {
            cli_theme = Some(true);
        } else if arg == "--dark" {
            cli_theme = Some(false);
        } else if arg == "--screenshot" {
            screenshot_out = args.next().map(PathBuf::from);
        } else if initial.is_none() {
            initial = Some(PathBuf::from(arg));
        }
    }
    let app_title = format!("eFootball CPK Manager v{}", env!("CARGO_PKG_VERSION"));
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(app_title.clone())
        .with_inner_size([1100.0, 600.0])
        .with_min_inner_size([820.0, 460.0])
        .with_drag_and_drop(true);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icon.png")) {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        &app_title,
        options,
        Box::new(move |cc| {
            let mut app = CpkToolApp::default();
            app.screenshot_out = screenshot_out;
            let start_light = cli_theme.unwrap_or_else(|| app.update_state.theme == "light");
            configure_ui(&cc.egui_ctx, start_light);
            Ok(Box::new(app.with_initial_target(initial, &cc.egui_ctx)))
        }),
    )
}
