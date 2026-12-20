# eFootball CPK Manager
<img width="800" alt="eFootballCPKManager_zCjLewifxZ" src="https://github.com/user-attachments/assets/f66cc9bd-81f1-4858-a3b0-923416d46721" />


Standalone Windows GUI and CLI written in Rust for unpacking and building eFootball CriWare `.cpk` archives, with automatic SHA-256 filename restoration.

## Download

Prebuilt portable Windows binaries are available on the [Releases](https://github.com/WelsonLiong/eFootball-CPK-Manager/releases/latest) page:

- **GUI (`eFootballCPKManager.exe`)** : Standalone desktop app with a graphical interface.
- **CLI (`efootball-cpk-cli.exe`)** : Standalone command-line tool for scripting and terminal use.
- **Portable Bundle (`eFootballCPKManager-vX.X.X-win64.zip`)** : Archive containing both the GUI and CLI executables.

## Features

- Streams CriWare CPK archives with `@UTF` XOR decryption, `CRILAYLA` decompression, and `ETOC` timestamp decoding.
- Automatically restores Konami's SHA-256 hashed TOC entries (`SHA256(UPPERCASE(rel_path))`) using built-in path tables, flow JSON reference scanning, `eFootball.exe` string scanning, and parallel uniform template sweeps. Restores 22 of 23 eFootball CPKs at 100% (4,416 / 4,430 entries overall).
- Builds valid CriWare CPKs from any folder (2048-byte aligned payloads, encrypted `@UTF`, sorted `TOC` IDs, `TocSize` including the 16-byte TOC packet header). Rebuild defaults to **Auto (6.2+)**: hashed files stay hashed, plain files stay plain, matching Konami's mixed v6.2+ TOC schema.

## CLI Usage

List entries in a CPK:

```powershell
efootball-cpk-cli.exe list "E:\SteamLibrary\steamapps\common\eFootball\cpk\dt200_console_all.cpk" --limit 20
```

Extract every entry, including unresolved 64-hex names, and write `.efootball_cpk_index.json` for a later rebuild:

```powershell
efootball-cpk-cli.exe extract "E:\SteamLibrary\steamapps\common\eFootball\cpk\dt870_console_win.cpk" "D:\out\dt870"
```

Skip unresolved hashed names:

```powershell
efootball-cpk-cli.exe extract "E:\SteamLibrary\steamapps\common\eFootball\cpk\dt250_console_all.cpk" "D:\out\dt250" --skip-unresolved
```

Build a CPK from a folder. Default mode is Auto: it reuses `.efootball_cpk_index.json` written during extract so hashed and plain TOC names are restored exactly. Use `--hash-names` to hash every path, or `--plain-names` for pre-6.2 archives:

```powershell
efootball-cpk-cli.exe extract "E:\SteamLibrary\steamapps\common\eFootball\cpk\dt870_console_win.cpk" "D:\out\dt870"
efootball-cpk-cli.exe build "D:\out\dt870" "D:\out\dt870_rebuilt.cpk"
efootball-cpk-cli.exe build "D:\out\dt870" "D:\out\dt870_hashed.cpk" --hash-names
efootball-cpk-cli.exe build "D:\out\dt000" "D:\out\dt000_plain.cpk" --plain-names
```

## Building from Source

```powershell
cargo build --release
cargo test --release
```

## License

Licensed under the [GNU General Public License v3.0](LICENSE).
