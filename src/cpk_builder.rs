//! Pure-Rust CriWare CPK archive builder.
//!
//! Produces eFootball-compatible CPK archives (Version 7, Revision 15, 2048-byte
//! aligned, encrypted @UTF headers/TOC, sorted TOC entries, uncompressed payloads).

use crate::cpk_index::{
    load_index, normalize_index_path, CpkIndexEntry, NameMode, INDEX_FILE_NAME,
};
use crate::cpk_unpacker::xor_utf;
use crate::path_resolver::{hash_cpk_path, is_hashed_path};
use chrono::{DateTime, Local};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};

pub const ALIGN: u64 = 2048;
pub const TOC_OFFSET: u64 = 2048;
const COPY_CHUNK: usize = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct BuildItem {
    pub src_path: PathBuf,
    pub rel_path: String,
    pub size: u64,
    pub update_datetime: String,
}

#[derive(Clone)]
enum FieldVal {
    U16(u16),
    U32(u32),
    U64(u64),
    Str(String),
    Bytes(Vec<u8>),
    None,
}

struct ColSpec {
    name: &'static str,
    storage: u8,
    ctype: u8,
    const_val: FieldVal,
}

fn align_up(value: u64, alignment: u64) -> u64 {
    let rem = value % alignment;
    if rem == 0 {
        value
    } else {
        value + (alignment - rem)
    }
}

fn serialize_utf(
    table_name: &str,
    columns: &[ColSpec],
    rows: &[HashMap<&'static str, FieldVal>],
) -> Vec<u8> {
    let mut string_pool: Vec<u8> = b"<NULL>\0".to_vec();
    let mut string_offsets: HashMap<String, u32> = HashMap::new();
    string_offsets.insert("<NULL>".to_string(), 0);
    let mut data_pool: Vec<u8> = Vec::new();

    fn add_str(
        string_pool: &mut Vec<u8>,
        string_offsets: &mut HashMap<String, u32>,
        text: &str,
    ) -> u32 {
        if let Some(&off) = string_offsets.get(text) {
            return off;
        }
        let off = string_pool.len() as u32;
        string_pool.extend_from_slice(text.as_bytes());
        string_pool.push(0);
        string_offsets.insert(text.to_string(), off);
        off
    }

    fn pack_val(
        buf: &mut Vec<u8>,
        string_pool: &mut Vec<u8>,
        string_offsets: &mut HashMap<String, u32>,
        data_pool: &mut Vec<u8>,
        ctype: u8,
        val: &FieldVal,
    ) {
        match (ctype, val) {
            (2, FieldVal::U16(v)) => buf.extend_from_slice(&v.to_be_bytes()),
            (4, FieldVal::U32(v)) => buf.extend_from_slice(&v.to_be_bytes()),
            (6, FieldVal::U64(v)) => buf.extend_from_slice(&v.to_be_bytes()),
            (10, FieldVal::Str(s)) => {
                let off = add_str(string_pool, string_offsets, s);
                buf.extend_from_slice(&off.to_be_bytes());
            }
            (11, FieldVal::Bytes(b)) => {
                let off = data_pool.len() as u32;
                let sz = b.len() as u32;
                data_pool.extend_from_slice(b);
                buf.extend_from_slice(&off.to_be_bytes());
                buf.extend_from_slice(&sz.to_be_bytes());
            }
            (2, _) => buf.extend_from_slice(&0u16.to_be_bytes()),
            (4, _) => buf.extend_from_slice(&0u32.to_be_bytes()),
            (6, _) => buf.extend_from_slice(&0u64.to_be_bytes()),
            (10, _) => buf.extend_from_slice(&0u32.to_be_bytes()),
            (11, _) => buf.extend_from_slice(&0u64.to_be_bytes()),
            _ => {}
        }
    }

    let table_name_off = add_str(&mut string_pool, &mut string_offsets, table_name);

    let mut col_defs: Vec<u8> = Vec::new();
    for col in columns {
        col_defs.push((col.storage & 0xF0) | (col.ctype & 0x0F));
        let noff = add_str(&mut string_pool, &mut string_offsets, col.name);
        col_defs.extend_from_slice(&noff.to_be_bytes());
        if col.storage == 0x30 {
            pack_val(
                &mut col_defs,
                &mut string_pool,
                &mut string_offsets,
                &mut data_pool,
                col.ctype,
                &col.const_val,
            );
        }
    }

    let mut rows_buf: Vec<u8> = Vec::new();
    let mut row_width: u16 = 0;
    for (r_idx, row) in rows.iter().enumerate() {
        let start = rows_buf.len();
        for col in columns {
            if col.storage == 0x50 {
                let val = row.get(col.name).unwrap_or(&FieldVal::None);
                pack_val(
                    &mut rows_buf,
                    &mut string_pool,
                    &mut string_offsets,
                    &mut data_pool,
                    col.ctype,
                    val,
                );
            }
        }
        if r_idx == 0 {
            row_width = (rows_buf.len() - start) as u16;
        }
    }

    let rows_offset = (32 + col_defs.len() - 8) as u32;
    let strings_offset = rows_offset + rows_buf.len() as u32;
    let data_offset = strings_offset + string_pool.len() as u32;
    let table_size = data_offset + data_pool.len() as u32;

    let mut out = Vec::with_capacity(table_size as usize + 8);
    out.extend_from_slice(b"@UTF");
    out.extend_from_slice(&table_size.to_be_bytes());
    out.extend_from_slice(&rows_offset.to_be_bytes());
    out.extend_from_slice(&strings_offset.to_be_bytes());
    out.extend_from_slice(&data_offset.to_be_bytes());
    out.extend_from_slice(&table_name_off.to_be_bytes());
    out.extend_from_slice(&(columns.len() as u16).to_be_bytes());
    out.extend_from_slice(&row_width.to_be_bytes());
    out.extend_from_slice(&(rows.len() as u32).to_be_bytes());
    out.extend_from_slice(&col_defs);
    out.extend_from_slice(&rows_buf);
    out.extend_from_slice(&string_pool);
    out.extend_from_slice(&data_pool);
    out
}

fn collect_recursive(root: &Path, dir: &Path, out: &mut Vec<BuildItem>) -> io::Result<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let meta = entry.metadata()?;
        if meta.is_dir() {
            collect_recursive(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if rel == INDEX_FILE_NAME || rel.ends_with(&format!("/{INDEX_FILE_NAME}")) {
                continue;
            }
            let dt = meta
                .modified()
                .ok()
                .map(|st| {
                    let local: DateTime<Local> = st.into();
                    local.format("%Y/%m/%d %H:%M:%S").to_string()
                })
                .unwrap_or_else(|| "0001/01/01 00:00:00".to_string());
            out.push(BuildItem {
                src_path: path,
                rel_path: rel,
                size: meta.len(),
                update_datetime: dt,
            });
        }
    }
    Ok(())
}

pub fn collect_folder_items(root_dir: &Path) -> io::Result<Vec<BuildItem>> {
    if !root_dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Not a directory: {}", root_dir.display()),
        ));
    }
    let mut items = Vec::new();
    collect_recursive(root_dir, root_dir, &mut items)?;
    items.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(items)
}

fn split_toc_path(path: &str) -> (String, String) {
    if let Some((d, f)) = path.rsplit_once('/') {
        (d.to_string(), f.to_string())
    } else {
        (String::new(), path.to_string())
    }
}

fn hashed_toc_name(rel_path: &str) -> (String, String) {
    if !rel_path.contains('/') && is_hashed_path(rel_path) {
        (String::new(), rel_path.to_ascii_lowercase())
    } else {
        (String::new(), hash_cpk_path(rel_path))
    }
}

fn make_toc_name(
    rel_path: &str,
    mode: NameMode,
    index: &HashMap<String, CpkIndexEntry>,
) -> (String, String) {
    let cleaned = normalize_index_path(rel_path);
    match mode {
        NameMode::HashAll => hashed_toc_name(&cleaned),
        NameMode::Plain => {
            if let Some(entry) = index.get(&cleaned) {
                if !entry.hashed {
                    return split_toc_path(&normalize_index_path(&entry.toc));
                }
            }
            split_toc_path(&cleaned)
        }
        NameMode::Auto => {
            if let Some(entry) = index.get(&cleaned) {
                if entry.hashed {
                    return hashed_toc_name(&cleaned);
                }
                return split_toc_path(&normalize_index_path(&entry.toc));
            }
            if !cleaned.contains('/') && is_hashed_path(&cleaned) {
                return (String::new(), cleaned.to_ascii_lowercase());
            }
            // No extract index: eFootball 6.2+ looks up most replaced archives by hash.
            hashed_toc_name(&cleaned)
        }
    }
}

fn index_from_items(items: &[BuildItem]) -> HashMap<String, CpkIndexEntry> {
    for item in items {
        let mut dir = item.src_path.parent().map(Path::to_path_buf);
        while let Some(cur) = dir {
            if let Some(index) = load_index(&cur) {
                return index.by_path();
            }
            dir = cur.parent().map(Path::to_path_buf);
        }
    }
    HashMap::new()
}

pub fn build_cpk<F>(
    items: &[BuildItem],
    output_cpk: &Path,
    hash_names: bool,
    encrypt_utf: bool,
    progress: F,
) -> io::Result<usize>
where
    F: FnMut(usize, usize, &str),
{
    let mode = if hash_names {
        NameMode::HashAll
    } else {
        NameMode::Plain
    };
    build_cpk_with_mode(items, output_cpk, mode, encrypt_utf, progress)
}

pub fn build_cpk_with_mode<F>(
    items: &[BuildItem],
    output_cpk: &Path,
    mode: NameMode,
    encrypt_utf: bool,
    mut progress: F,
) -> io::Result<usize>
where
    F: FnMut(usize, usize, &str),
{
    if items.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "No files to pack into CPK.",
        ));
    }

    let index = index_from_items(items);
    let mut prepared: Vec<(String, String, &BuildItem)> = items
        .iter()
        .map(|it| {
            let (d, f) = make_toc_name(&it.rel_path, mode, &index);
            (d, f, it)
        })
        .collect();
    prepared.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));

    let toc_columns = vec![
        ColSpec {
            name: "DirName",
            storage: 0x50,
            ctype: 10,
            const_val: FieldVal::None,
        },
        ColSpec { name: "FileName", storage: 0x50, ctype: 10, const_val: FieldVal::None },
        ColSpec { name: "FileSize", storage: 0x50, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "ExtractSize", storage: 0x50, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "FileOffset", storage: 0x50, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "ID", storage: 0x50, ctype: 4, const_val: FieldVal::None },
        ColSpec {
            name: "UserString",
            storage: 0x30,
            ctype: 10,
            const_val: FieldVal::Str("<NULL>".to_string()),
        },
    ];

    let placeholder_rows: Vec<HashMap<&'static str, FieldVal>> = prepared
        .iter()
        .enumerate()
        .map(|(idx, (d, f, it))| {
            let mut m = HashMap::new();
            m.insert("DirName", FieldVal::Str(d.clone()));
            m.insert("FileName", FieldVal::Str(f.clone()));
            m.insert("FileSize", FieldVal::U32(it.size as u32));
            m.insert("ExtractSize", FieldVal::U32(it.size as u32));
            m.insert("FileOffset", FieldVal::U64(0));
            m.insert("ID", FieldVal::U32(idx as u32));
            m
        })
        .collect();
    let toc_size = serialize_utf("CpkTocInfo", &toc_columns, &placeholder_rows).len() as u64;
    let content_offset = align_up(TOC_OFFSET + 16 + toc_size, ALIGN);

    let mut cursor = content_offset;
    let mut total_data_size: u64 = 0;
    let mut toc_rows = Vec::with_capacity(prepared.len());
    for (idx, (d, f, it)) in prepared.iter().enumerate() {
        let mut m = HashMap::new();
        m.insert("DirName", FieldVal::Str(d.clone()));
        m.insert("FileName", FieldVal::Str(f.clone()));
        m.insert("FileSize", FieldVal::U32(it.size as u32));
        m.insert("ExtractSize", FieldVal::U32(it.size as u32));
        m.insert("FileOffset", FieldVal::U64(cursor - TOC_OFFSET));
        m.insert("ID", FieldVal::U32(idx as u32));
        toc_rows.push(m);
        total_data_size += it.size;
        cursor = align_up(cursor + it.size, ALIGN);
    }

    let content_size = cursor - content_offset;
    let mut toc_utf = serialize_utf("CpkTocInfo", &toc_columns, &toc_rows);
    if encrypt_utf {
        xor_utf(&mut toc_utf);
    }

    let header_columns = vec![
        ColSpec { name: "UpdateDateTime", storage: 0x50, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "FileSize", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "ContentOffset", storage: 0x50, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "ContentSize", storage: 0x50, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "TocOffset", storage: 0x50, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "TocSize", storage: 0x50, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "TocCrc", storage: 0x10, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "HtocOffset", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "HtocSize", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "EtocOffset", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "EtocSize", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "ItocOffset", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "ItocSize", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "ItocCrc", storage: 0x10, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "GtocOffset", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "GtocSize", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "GtocCrc", storage: 0x10, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "HgtocOffset", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "HgtocSize", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "EnabledPackedSize", storage: 0x50, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "EnabledDataSize", storage: 0x50, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "TotalDataSize", storage: 0x10, ctype: 6, const_val: FieldVal::None },
        ColSpec { name: "Tocs", storage: 0x10, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "Files", storage: 0x50, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "Groups", storage: 0x50, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "Attrs", storage: 0x50, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "TotalFiles", storage: 0x10, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "Directories", storage: 0x10, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "Updates", storage: 0x10, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "Version", storage: 0x50, ctype: 2, const_val: FieldVal::None },
        ColSpec { name: "Revision", storage: 0x50, ctype: 2, const_val: FieldVal::None },
        ColSpec { name: "Align", storage: 0x50, ctype: 2, const_val: FieldVal::None },
        ColSpec { name: "Sorted", storage: 0x50, ctype: 2, const_val: FieldVal::None },
        ColSpec { name: "EnableFileName", storage: 0x50, ctype: 2, const_val: FieldVal::None },
        ColSpec { name: "EID", storage: 0x10, ctype: 2, const_val: FieldVal::None },
        ColSpec { name: "CpkMode", storage: 0x50, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "Tvers", storage: 0x50, ctype: 10, const_val: FieldVal::None },
        ColSpec { name: "Comment", storage: 0x10, ctype: 10, const_val: FieldVal::None },
        ColSpec { name: "Codec", storage: 0x50, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "DpkItoc", storage: 0x50, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "EnableTocCrc", storage: 0x50, ctype: 2, const_val: FieldVal::None },
        ColSpec { name: "EnableFileCrc", storage: 0x50, ctype: 2, const_val: FieldVal::None },
        ColSpec { name: "CrcMode", storage: 0x50, ctype: 4, const_val: FieldVal::None },
        ColSpec { name: "CrcTable", storage: 0x50, ctype: 11, const_val: FieldVal::None },
        ColSpec { name: "AlignHighBit", storage: 0x50, ctype: 2, const_val: FieldVal::None },
    ];

    let mut hdr_row = HashMap::new();
    hdr_row.insert("UpdateDateTime", FieldVal::U64(0));
    hdr_row.insert("ContentOffset", FieldVal::U64(content_offset));
    hdr_row.insert("ContentSize", FieldVal::U64(content_size));
    hdr_row.insert("TocOffset", FieldVal::U64(TOC_OFFSET));
    // CriWare TocSize is the full TOC packet, including the 16-byte "TOC " header.
    hdr_row.insert("TocSize", FieldVal::U64(toc_utf.len() as u64 + 16));
    hdr_row.insert("EnabledPackedSize", FieldVal::U64(total_data_size));
    hdr_row.insert("EnabledDataSize", FieldVal::U64(total_data_size));
    hdr_row.insert("Files", FieldVal::U32(prepared.len() as u32));
    hdr_row.insert("Groups", FieldVal::U32(0));
    hdr_row.insert("Attrs", FieldVal::U32(0));
    hdr_row.insert("Version", FieldVal::U16(7));
    hdr_row.insert("Revision", FieldVal::U16(15));
    hdr_row.insert("Align", FieldVal::U16(ALIGN as u16));
    hdr_row.insert("Sorted", FieldVal::U16(1));
    hdr_row.insert("EnableFileName", FieldVal::U16(1));
    hdr_row.insert("CpkMode", FieldVal::U32(1));
    hdr_row.insert(
        "Tvers",
        FieldVal::Str("CPKMC2.51.00, DLL0.00.00".to_string()),
    );
    hdr_row.insert("Codec", FieldVal::U32(0));
    hdr_row.insert("DpkItoc", FieldVal::U32(0));
    hdr_row.insert("EnableTocCrc", FieldVal::U16(0));
    hdr_row.insert("EnableFileCrc", FieldVal::U16(0));
    hdr_row.insert("CrcMode", FieldVal::U32(0));
    hdr_row.insert("CrcTable", FieldVal::Bytes(Vec::new()));
    hdr_row.insert("AlignHighBit", FieldVal::U16(0));

    let mut cpk_utf = serialize_utf("CpkHeader", &header_columns, &[hdr_row]);
    if encrypt_utf {
        xor_utf(&mut cpk_utf);
    }

    if let Some(parent) = output_cpk.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut out_fh = File::create(output_cpk)?;
    let mut hdr_block = vec![0u8; TOC_OFFSET as usize];
    hdr_block[0..4].copy_from_slice(b"CPK ");
    hdr_block[8..16].copy_from_slice(&(cpk_utf.len() as u64).to_le_bytes());
    hdr_block[16..16 + cpk_utf.len()].copy_from_slice(&cpk_utf);
    hdr_block[(TOC_OFFSET as usize - 6)..(TOC_OFFSET as usize)].copy_from_slice(b"(c)CRI");
    out_fh.write_all(&hdr_block)?;

    out_fh.write_all(b"TOC ")?;
    out_fh.write_all(&0u32.to_le_bytes())?;
    out_fh.write_all(&(toc_utf.len() as u64).to_le_bytes())?;
    out_fh.write_all(&toc_utf)?;
    let pos = out_fh.stream_position()?;
    if content_offset > pos {
        out_fh.write_all(&vec![0u8; (content_offset - pos) as usize])?;
    }

    let total = prepared.len();
    let mut copy_buf = vec![0u8; COPY_CHUNK];
    let zeros = [0u8; ALIGN as usize];
    for (idx, (_, _, item)) in prepared.iter().enumerate() {
        let mut src_fh = File::open(&item.src_path)?;
        loop {
            let n = src_fh.read(&mut copy_buf)?;
            if n == 0 {
                break;
            }
            out_fh.write_all(&copy_buf[..n])?;
        }
        let rem = (out_fh.stream_position()? % ALIGN) as usize;
        let is_last = idx + 1 == total;
        if rem != 0 && !is_last {
            out_fh.write_all(&zeros[..(ALIGN as usize - rem)])?;
        }
        let step = idx + 1;
        if step == 1 || step == total || step % 50 == 0 {
            progress(step, total, &item.rel_path);
        }
    }

    Ok(total)
}
