# eFootball CPK Manager

Standalone Windows GUI and CLI for unpacking and building Konami eFootball CriWare `.cpk` archives, with automatic SHA-256 filename restoration.

## Download

Prebuilt Windows binaries (`eFootballCPKManager.exe` and `efootball-cpk-cli.exe`) are available on the [latest release](https://github.com/WelsonLiong/eFootball-CPK-Manager/releases/latest) page.

Neither executable requires Python or external runtime DLLs.

## Features

- Streams CriWare CPK archives with `@UTF` XOR decryption, `CRILAYLA` decompression, and `ETOC` timestamp decoding.
- Automatically restores Konami's SHA-256 hashed TOC entries (`SHA256(UPPERCASE(rel_path))`) using built-in path tables, flow JSON reference scanning, `eFootball.exe` string scanning, and parallel uniform template sweeps. Restores 22 of 23 eFootball CPKs at 100% (4,416 / 4,430 entries overall).
- Keeps extracted file contents raw (exact bytes stored in the CPK) and skips unresolved 64-character hex filenames by default on Extract All.
- Builds valid CriWare CPKs from any folder (2048-byte aligned payloads, encrypted `@UTF`, sorted `TOC` IDs). Plain paths are written by default; enable `Hash filenames` (or `--hash-names`) to hash paths for Konami's v6.2+ loader.
- Desktop GUI with 8 sortable columns, live filtering, drag-and-drop for `.cpk` files and folders, right-click context menu, archive info dialog, and background worker threads.

## CLI Usage

List entries in a CPK:

```powershell
efootball-cpk-cli.exe list "E:\SteamLibrary\steamapps\common\eFootball\cpk\dt200_console_all.cpk" --limit 20
```

Extract all resolved entries:

```powershell
efootball-cpk-cli.exe extract "E:\SteamLibrary\steamapps\common\eFootball\cpk\dt870_console_win.cpk" "D:\out\dt870"
```

Include unresolved 64-hex entries during extraction:

```powershell
efootball-cpk-cli.exe extract "E:\SteamLibrary\steamapps\common\eFootball\cpk\dt250_console_all.cpk" "D:\out\dt250" --include-unresolved
```

Build a CPK from a folder (plain paths by default, add `--hash-names` for hashed TOC paths):

```powershell
efootball-cpk-cli.exe build "D:\out\dt870" "D:\out\dt870_rebuilt.cpk"
efootball-cpk-cli.exe build "D:\out\dt870" "D:\out\dt870_hashed.cpk" --hash-names
```

## Building from Source

```powershell
cargo build --release
cargo test --release
```

## License

Licensed under the [GNU General Public License v3.0](LICENSE).
