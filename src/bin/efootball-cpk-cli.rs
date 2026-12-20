//! Command-line interface for eFootball CPK Manager.

use clap::{Parser, Subcommand};
use efootball_cpk_manager::cpk_builder::{build_cpk_with_mode, collect_folder_items};
use efootball_cpk_manager::cpk_index::NameMode;
use efootball_cpk_manager::cpk_unpacker::{extract_entries, list_cpk_entries, resolve_cpk_entries};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "efootball-cpk-cli", about = "Fast Rust CPK unpacker & builder for eFootball")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// List files inside a CPK archive (with automatic filename restoration)
    List {
        cpk: PathBuf,
        #[arg(long, default_value_t = 0)]
        limit: usize,
        #[arg(long)]
        exe: Option<PathBuf>,
        #[arg(long)]
        dict: Option<PathBuf>,
    },
    /// Extract files from a CPK archive
    Extract {
        cpk: PathBuf,
        output: Option<PathBuf>,
        #[arg(long)]
        filter: Option<String>,
        #[arg(long)]
        include_hashed: bool,
        /// Skip unresolved 64-hex names instead of extracting them for a complete rebuild
        #[arg(long)]
        skip_unresolved: bool,
        #[arg(long)]
        exe: Option<PathBuf>,
        #[arg(long)]
        dict: Option<PathBuf>,
    },
    /// Pack a folder into an eFootball-compatible CPK archive
    Build {
        folder: PathBuf,
        output: Option<PathBuf>,
        /// Hash every TOC filename
        #[arg(long)]
        hash_names: bool,
        /// Write plain TOC paths (pre-6.2 archives such as dt000)
        #[arg(long)]
        plain_names: bool,
    },
}

fn matches_filter(path: &str, filter: &str) -> bool {
    let p = path.to_ascii_lowercase();
    let f = filter.to_ascii_lowercase().replace('*', "");
    p.contains(&f)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    match cli.command {
        Commands::List {
            cpk,
            limit,
            exe,
            dict,
        } => {
            let raw = list_cpk_entries(&cpk)?;
            let (entries, resolved, hashed) =
                resolve_cpk_entries(raw, Some(&cpk), exe.as_deref(), dict.as_deref());
            let name = cpk.file_name().and_then(|n| n.to_str()).unwrap_or("CPK");
            if hashed > 0 {
                println!("{name}: {} file(s) (restored {resolved}/{hashed} hashed names)", entries.len());
            } else {
                println!("{name}: {} file(s)", entries.len());
            }
            let max_show = if limit == 0 { entries.len() } else { limit.min(entries.len()) };
            for (idx, e) in entries.iter().take(max_show).enumerate() {
                println!("[{idx:5}] {:10} B  {}", e.extract_size, e.rel_path);
            }
            if entries.len() > max_show {
                println!("... ({} more)", entries.len() - max_show);
            }
        }
        Commands::Extract {
            cpk,
            output,
            filter,
            include_hashed: _,
            skip_unresolved,
            exe,
            dict,
        } => {
            let out = output.unwrap_or_else(|| cpk.with_extension(""));
            let raw = list_cpk_entries(&cpk)?;
            let (mut entries, resolved, hashed) =
                resolve_cpk_entries(raw, Some(&cpk), exe.as_deref(), dict.as_deref());
            if hashed > 0 {
                println!("Restored {resolved}/{hashed} hashed filename(s)");
            }
            if let Some(f) = filter {
                entries.retain(|e| matches_filter(&e.rel_path, &f));
            }
            let (count, skipped) = extract_entries(&cpk, &entries, &out, skip_unresolved, |i, n, p| {
                println!("[{i}/{n}] {p}");
            })?;
            if skipped > 0 {
                println!("Extracted {count} file(s) to {} (skipped {skipped} unresolved hashed)", out.display());
            } else {
                println!("Extracted {count} file(s) to {}", out.display());
            }
        }
        Commands::Build {
            folder,
            output,
            hash_names,
            plain_names,
        } => {
            let out = output.unwrap_or_else(|| folder.with_extension("cpk"));
            let items = collect_folder_items(&folder)?;
            let mode = if hash_names {
                NameMode::HashAll
            } else if plain_names {
                NameMode::Plain
            } else {
                NameMode::Auto
            };
            let count = build_cpk_with_mode(&items, &out, mode, true, |i, n, p| {
                println!("[{i}/{n}] {p}");
            })?;
            println!("Built {} ({count} file(s), {})", out.display(), mode.label());
        }
    }
    Ok(())
}
