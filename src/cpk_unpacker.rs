//! Streaming CriWare CPK reader, @UTF decryptor, and CRILAYLA decompressor.

use crate::cpk_index::{toc_is_hashed, write_index, CpkIndex, CpkIndexEntry};
use crate::path_resolver::{detect_efootball_exe, is_hashed_path, resolve_hashes};
use chrono::{DateTime, Local, TimeZone};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub const UTF_MAGIC: &[u8; 4] = b"@UTF";
pub const CRILAYLA_MAGIC: &[u8; 8] = b"CRILAYLA";
pub const DEFAULT_DATETIME: &str = "0001/01/01 00:00:00";

#[derive(Debug, Clone)]
pub struct CpkEntry {
    pub rel_path: String,
    pub raw_path: String,
    pub offset: u64,
    pub file_size: u64,
    pub extract_size: u64,
    pub update_datetime: String,
}

#[derive(Debug, Clone)]
pub enum UtfVal {
    U8(u8),
    I8(i8),
    U16(u16),
    I16(i16),
    U32(u32),
    I32(i32),
    U64(u64),
    I64(i64),
    F32(f32),
    Str(String),
    Bytes(Vec<u8>),
    Null,
}

impl UtfVal {
    pub fn as_u64(&self) -> u64 {
        match *self {
            UtfVal::U8(v) => v as u64,
            UtfVal::I8(v) => v as u64,
            UtfVal::U16(v) => v as u64,
            UtfVal::I16(v) => v as u64,
            UtfVal::U32(v) => v as u64,
            UtfVal::I32(v) => v as u64,
            UtfVal::U64(v) => v,
            UtfVal::I64(v) => v as u64,
            _ => 0,
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            UtfVal::Str(s) => s.as_str(),
            _ => "",
        }
    }
}

pub fn xor_utf(buf: &mut [u8]) {
    let mut m: u8 = 0x5F;
    for b in buf.iter_mut() {
        *b ^= m;
        m = m.wrapping_mul(0x15);
    }
}

fn decrypt_utf(raw: &[u8]) -> io::Result<Vec<u8>> {
    if raw.len() < 4 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Truncated @UTF block"));
    }
    if &raw[..4] == UTF_MAGIC {
        return Ok(raw.to_vec());
    }
    let mut out = raw.to_vec();
    xor_utf(&mut out);
    if &out[..4] != UTF_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid or unsupported @UTF table in CPK",
        ));
    }
    Ok(out)
}

fn read_u16_be(buf: &[u8], off: usize) -> u16 {
    u16::from_be_bytes([buf[off], buf[off + 1]])
}

fn read_u32_be(buf: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn read_u64_be(buf: &[u8], off: usize) -> u64 {
    u64::from_be_bytes([
        buf[off],
        buf[off + 1],
        buf[off + 2],
        buf[off + 3],
        buf[off + 4],
        buf[off + 5],
        buf[off + 6],
        buf[off + 7],
    ])
}

fn read_cstr(buf: &[u8], offset: usize) -> String {
    if offset >= buf.len() {
        return String::new();
    }
    let slice = &buf[offset..];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

fn read_utf_value(
    buf: &[u8],
    pos: usize,
    ctype: u8,
    strings_offset: usize,
    data_offset: usize,
) -> io::Result<(UtfVal, usize)> {
    match ctype {
        0 => Ok((UtfVal::U8(buf[pos]), pos + 1)),
        1 => Ok((UtfVal::I8(buf[pos] as i8), pos + 1)),
        2 => Ok((UtfVal::U16(read_u16_be(buf, pos)), pos + 2)),
        3 => Ok((UtfVal::I16(read_u16_be(buf, pos) as i16), pos + 2)),
        4 => Ok((UtfVal::U32(read_u32_be(buf, pos)), pos + 4)),
        5 => Ok((UtfVal::I32(read_u32_be(buf, pos) as i32), pos + 4)),
        6 => Ok((UtfVal::U64(read_u64_be(buf, pos)), pos + 8)),
        7 => Ok((UtfVal::I64(read_u64_be(buf, pos) as i64), pos + 8)),
        8 => Ok((UtfVal::F32(f32::from_bits(read_u32_be(buf, pos))), pos + 4)),
        10 => {
            let off = read_u32_be(buf, pos) as usize;
            Ok((UtfVal::Str(read_cstr(buf, strings_offset + off)), pos + 4))
        }
        11 => {
            let off = read_u32_be(buf, pos) as usize;
            let sz = read_u32_be(buf, pos + 4) as usize;
            let start = data_offset + off;
            let end = (start + sz).min(buf.len());
            Ok((UtfVal::Bytes(buf[start..end].to_vec()), pos + 8))
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Unsupported @UTF column type: {ctype}"),
        )),
    }
}

pub fn parse_utf(raw: &[u8]) -> io::Result<Vec<HashMap<String, UtfVal>>> {
    let buf = decrypt_utf(raw)?;
    if buf.len() < 32 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "@UTF header too short"));
    }
    let rows_offset = read_u32_be(&buf, 8) as usize + 8;
    let strings_offset = read_u32_be(&buf, 12) as usize + 8;
    let data_offset = read_u32_be(&buf, 16) as usize + 8;
    let col_count = read_u16_be(&buf, 24) as usize;
    let row_width = read_u16_be(&buf, 26) as usize;
    let row_count = read_u32_be(&buf, 28) as usize;

    let mut pos = 32usize;
    let mut cols: Vec<(String, u8, u8, UtfVal)> = Vec::with_capacity(col_count);
    for _ in 0..col_count {
        let flags = buf[pos];
        pos += 1;
        let name_off = read_u32_be(&buf, pos) as usize;
        pos += 4;
        let name = read_cstr(&buf, strings_offset + name_off);
        let storage = flags & 0xF0;
        let ctype = flags & 0x0F;
        let const_val = if storage == 0x30 {
            let (v, next_pos) = read_utf_value(&buf, pos, ctype, strings_offset, data_offset)?;
            pos = next_pos;
            v
        } else {
            UtfVal::Null
        };
        cols.push((name, storage, ctype, const_val));
    }

    let mut rows = Vec::with_capacity(row_count);
    for r in 0..row_count {
        let mut rpos = rows_offset + r * row_width;
        let mut row = HashMap::with_capacity(col_count);
        for (name, storage, ctype, const_val) in &cols {
            let val = match *storage {
                0x50 => {
                    let (v, next_pos) =
                        read_utf_value(&buf, rpos, *ctype, strings_offset, data_offset)?;
                    rpos = next_pos;
                    v
                }
                0x30 => const_val.clone(),
                _ => UtfVal::Null,
            };
            row.insert(name.clone(), val);
        }
        rows.push(row);
    }
    Ok(rows)
}

pub fn decompress_crilayla(buf: &[u8]) -> Vec<u8> {
    if buf.len() < 16 || &buf[..8] != CRILAYLA_MAGIC {
        return buf.to_vec();
    }
    let uncomp_size = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
    let header_offset = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]) as usize;

    let mut result = vec![0u8; uncomp_size + 0x100];
    let hdr_start = 0x10 + header_offset;
    result[..0x100].copy_from_slice(&buf[hdr_start..hdr_start + 0x100]);

    let mut bit_pos: isize = (buf.len() as isize) - 0x100 - 1;
    let mut pool: u8 = 0;
    let mut left: u32 = 0;

    let mut get_bits = |count: u32| -> usize {
        let mut res: usize = 0;
        let mut produced: u32 = 0;
        while produced < count {
            if left == 0 {
                pool = if bit_pos >= 0 { buf[bit_pos as usize] } else { 0 };
                bit_pos -= 1;
                left = 8;
            }
            let take = left.min(count - produced);
            let mask = (1u32 << take) - 1;
            let bits = ((pool as u32) >> (left - take)) & mask;
            res = (res << take) | (bits as usize);
            left -= take;
            produced += take;
        }
        res
    };

    let mut output: usize = 0;
    let end: usize = 0x100 + uncomp_size - 1;
    const LENS: [u32; 4] = [2, 3, 5, 8];

    while output < uncomp_size {
        if get_bits(1) > 0 {
            let mut back_off = end - output + get_bits(13) + 3;
            let mut length: usize = 3;
            let mut broke = false;
            for &lvl in &LENS {
                let lv = get_bits(lvl);
                length += lv;
                if lv != ((1usize << lvl) - 1) {
                    broke = true;
                    break;
                }
            }
            if !broke {
                loop {
                    let lv = get_bits(8);
                    length += lv;
                    if lv != 0xFF {
                        break;
                    }
                }
            }
            for _ in 0..length {
                result[end - output] = result[back_off];
                back_off -= 1;
                output += 1;
            }
        } else {
            result[end - output] = get_bits(8) as u8;
            output += 1;
        }
    }

    result
}

fn read_table_block(
    fh: &mut File,
    offset: u64,
    expected_tag: &[u8; 4],
) -> io::Result<Vec<HashMap<String, UtfVal>>> {
    fh.seek(SeekFrom::Start(offset))?;
    let mut hdr = [0u8; 16];
    fh.read_exact(&mut hdr)?;
    if &hdr[..4] != expected_tag {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Expected {:?} at 0x{:X}, got {:?}",
                std::str::from_utf8(expected_tag).unwrap_or("?"),
                offset,
                &hdr[..4]
            ),
        ));
    }
    let size = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as usize;
    let mut payload = vec![0u8; size];
    fh.read_exact(&mut payload)?;
    parse_utf(&payload)
}

fn format_cri_datetime(packed: u64) -> String {
    if packed == 0 {
        return DEFAULT_DATETIME.to_string();
    }
    if packed > 0x0100_0000_0000_0000 {
        let unix_secs = ((packed as i128) - 116_444_736_000_000_000) / 10_000_000;
        if let Some(dt) = DateTime::from_timestamp(unix_secs as i64, 0) {
            let local: DateTime<Local> = Local.from_utc_datetime(&dt.naive_utc());
            return local.format("%Y/%m/%d %H:%M:%S").to_string();
        }
    }
    let year = (packed >> 26) & 0x3FFF;
    let month = (packed >> 22) & 0xF;
    let day = (packed >> 17) & 0x1F;
    let hour = (packed >> 12) & 0x1F;
    let minute = (packed >> 6) & 0x3F;
    let second = packed & 0x3F;
    if (1900..=2200).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day) {
        return format!("{year:04}/{month:02}/{day:02} {hour:02}:{minute:02}:{second:02}");
    }
    DEFAULT_DATETIME.to_string()
}

pub fn list_cpk_entries(cpk_path: &Path) -> io::Result<Vec<CpkEntry>> {
    let mut fh = File::open(cpk_path)?;
    let info_rows = read_table_block(&mut fh, 0, b"CPK ")?;
    let info = info_rows
        .first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "Empty CPK header"))?;

    let toc_offset = info.get("TocOffset").map(|v| v.as_u64()).unwrap_or(0);
    let toc_size = info.get("TocSize").map(|v| v.as_u64()).unwrap_or(0);
    if toc_offset == 0 || toc_size == 0 {
        return Ok(Vec::new());
    }

    let content_offset = info.get("ContentOffset").map(|v| v.as_u64()).unwrap_or(0);
    let base_offset = if content_offset != 0 {
        toc_offset.min(content_offset)
    } else {
        toc_offset
    };

    let toc = read_table_block(&mut fh, toc_offset, b"TOC ")?;

    let etoc_offset = info.get("EtocOffset").map(|v| v.as_u64()).unwrap_or(0);
    let etoc_size = info.get("EtocSize").map(|v| v.as_u64()).unwrap_or(0);
    let etoc_dates: Vec<String> = if etoc_offset != 0 && etoc_size != 0 {
        read_table_block(&mut fh, etoc_offset, b"ETOC")
            .map(|rows| {
                rows.into_iter()
                    .map(|r| format_cri_datetime(r.get("UpdateDateTime").map(|v| v.as_u64()).unwrap_or(0)))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let mut entries = Vec::with_capacity(toc.len());
    for (idx, item) in toc.iter().enumerate() {
        let dir_name = item
            .get("DirName")
            .map(|v| v.as_str())
            .unwrap_or("")
            .replace('\\', "/");
        let dir_name = dir_name.trim_matches('/');
        let file_name = item
            .get("FileName")
            .map(|v| v.as_str())
            .unwrap_or("")
            .replace('\\', "/");
        let file_name = file_name.trim_matches('/');
        let rel = if dir_name.is_empty() {
            file_name.to_string()
        } else {
            format!("{dir_name}/{file_name}")
        };
        let file_off = base_offset + item.get("FileOffset").map(|v| v.as_u64()).unwrap_or(0);
        let file_size = item.get("FileSize").map(|v| v.as_u64()).unwrap_or(0);
        let extract_size = item
            .get("ExtractSize")
            .map(|v| v.as_u64())
            .filter(|&s| s > 0)
            .unwrap_or(file_size);
        let dt = etoc_dates
            .get(idx)
            .cloned()
            .unwrap_or_else(|| DEFAULT_DATETIME.to_string());

        entries.push(CpkEntry {
            raw_path: rel.clone(),
            rel_path: rel,
            offset: file_off,
            file_size,
            extract_size,
            update_datetime: dt,
        });
    }

    Ok(entries)
}

pub fn resolve_cpk_entries(
    entries: Vec<CpkEntry>,
    cpk_path: Option<&Path>,
    exe_path: Option<&Path>,
    dict_path: Option<&Path>,
) -> (Vec<CpkEntry>, usize, usize) {
    let hashed_names: Vec<String> = entries
        .iter()
        .filter(|e| is_hashed_path(&e.rel_path))
        .map(|e| e.rel_path.clone())
        .collect();
    if hashed_names.is_empty() {
        return (entries, 0, 0);
    }

    let detected = exe_path
        .map(|p| p.to_path_buf())
        .or_else(|| cpk_path.and_then(detect_efootball_exe));

    let hash_map = resolve_hashes(
        &hashed_names,
        detected.as_deref(),
        dict_path,
        cpk_path,
        Some(&entries),
    );

    let hashed_count = hashed_names.len();
    let mut resolved_count = 0usize;
    let out = entries
        .into_iter()
        .map(|mut e| {
            if let Some(mapped) = hash_map.get(&e.rel_path.to_ascii_lowercase()) {
                resolved_count += 1;
                e.rel_path = mapped.clone();
            }
            e
        })
        .collect();

    (out, resolved_count, hashed_count)
}

pub fn extract_entries<F>(
    cpk_path: &Path,
    entries: &[CpkEntry],
    output_dir: &Path,
    skip_unresolved: bool,
    mut progress: F,
) -> io::Result<(usize, usize)>
where
    F: FnMut(usize, usize, &str),
{
    let mut to_extract: Vec<&CpkEntry> = Vec::with_capacity(entries.len());
    let mut skipped = 0usize;
    for e in entries {
        if skip_unresolved && is_hashed_path(&e.rel_path) {
            skipped += 1;
            continue;
        }
        to_extract.push(e);
    }

    fs::create_dir_all(output_dir)?;
    let total = to_extract.len();
    let mut fh = File::open(cpk_path)?;

    for (i, entry) in to_extract.iter().enumerate() {
        fh.seek(SeekFrom::Start(entry.offset))?;
        let mut raw = vec![0u8; entry.file_size as usize];
        fh.read_exact(&mut raw)?;
        let data = decompress_crilayla(&raw);

        let dest = output_dir.join(&entry.rel_path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dest, &data)?;

        let idx = i + 1;
        if idx == 1 || idx == total || idx % 50 == 0 {
            progress(idx, total, &entry.rel_path);
        }
    }

    let source_name = cpk_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("archive.cpk")
        .to_string();
    let index = CpkIndex::new(
        source_name,
        to_extract
            .iter()
            .map(|e| CpkIndexEntry {
                path: e.rel_path.replace('\\', "/"),
                toc: e.raw_path.replace('\\', "/"),
                hashed: toc_is_hashed(&e.raw_path),
            })
            .collect(),
    );
    write_index(output_dir, &index)?;

    Ok((total, skipped))
}
