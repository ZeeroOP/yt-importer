# AlwaysOn Importer

An app for Windows, Mac and Linux for AlwaysOn customers: paste a YouTube playlist, channel or links, and the videos appear in the AlwaysOn library.

Videos are downloaded on the customer's computer because YouTube blocks downloads from servers, then uploaded through the resumable upload API.

**Download links for customers** (always the newest version):

- Windows: `https://github.com/ZeeroOP/yt-importer/releases/latest/download/AlwaysOn-Importer-Setup.exe`
- Mac (Apple and Intel chips, macOS 13 or newer): `https://github.com/ZeeroOP/yt-importer/releases/latest/download/AlwaysOn-Importer-Mac.dmg`
- Linux (64-bit Intel/AMD; Ubuntu 22.04, Mint 21, Debian 12, Fedora, Arch, SteamOS or newer): `https://github.com/ZeeroOP/yt-importer/releases/latest/download/AlwaysOn-Importer-Linux.AppImage`

The app has no paid certificates, so the first start shows a warning:

- Windows: **More info**, then **Run anyway**.
- Mac: drag the app to Applications and open it once. Then **System Settings, Privacy & Security, Open Anyway**.
- Linux has no warning, but the file must be allowed to run: right-click, **Properties**, **Executable as Program** (or `chmod +x`). It updates itself in place, so keep it in a folder you may write to.

## First-time setup of this repo

1. Create the GitHub repo `ZeeroOP/yt-importer`. It must be **public**: installed apps read updates from its releases without a login. It contains no secrets.
2. Under Settings, Secrets and variables, Actions, add the secret `TAURI_SIGNING_PRIVATE_KEY` with the content of `%USERPROFILE%\.tauri\alwayson-importer.key`.
3. **Back that file up somewhere safe.** Installed apps only accept updates signed with it. If it is lost, every customer has to reinstall by hand.
4. Push `main`. The first release is 1.0.0.

## Releases

Every push to `main` is tested and built for Windows, Mac and Linux, and released if it contains a change for customers. If one of them fails, nothing is released.

| Commit | Release |
|---|---|
| `feat: ...` | 1.2.3 to 1.3.0 |
| `fix: ...`, `perf: ...`, `build(deps): ...` | 1.2.3 to 1.2.4 |
| `feat!: ...` or a `BREAKING CHANGE:` line | 1.2.3 to 2.0.0 |
| `docs:`, `chore:`, `ci:`, `refactor:`, `test:` | none |

The commit texts become the release notes. The version is never committed, the files say 0.0.0.

## How it stays up to date

- **The app** looks for a release at every start and installs it before anything else. While it is open it checks every 4 hours and offers a restart.
- **yt-dlp** comes with the app. The app installs new nightly builds (checked at start, every 3 hours, and whenever YouTube refuses a download for an unknown reason), verifies the checksum, and only switches once the new one starts. Videos that failed are then tried again.
- **FFmpeg and QuickJS** are pinned in `scripts/tools.json` and change with app releases. For Mac and Linux, `scripts/build-ffmpeg.sh` builds a small FFmpeg from source.

## Development

Needs Node 24+, Rust, and the Visual Studio C++ build tools (Windows) the Xcode command line tools (Mac), or the packages listed in `.github/workflows/ci.yml` (Linux).

```
npm install
npm run tools        # downloads yt-dlp, FFmpeg and QuickJS
npm run dev
```

Use another server with environment variables: `ALWAYSON_SITE=https://dev.alwayson.gg` and `ALWAYSON_API=https://dev-api.alwayson.gg`.

| Check | Command |
|---|---|
| Rust | `cargo test` in `src-tauri` (add `-- --ignored` for the one that downloads yt-dlp) |
| Version script | `npm test` |
| Whole app on Windows, with real YouTube downloads | `npx tauri build --debug --no-bundle`, then `npm run test:app` |
| Built Mac or Linux app (part of every release, on five Linux systems) | `node tests/built.mjs <path>` |

## Code

| File | What it does |
|---|---|
| `src-tauri/src/links.rs` | Finds links in pasted text |
| `src-tauri/src/ytdlp.rs` | Lookups, downloads, quality, error messages |
| `src-tauri/src/queue.rs` | The import queue, saved in `queue.json` |
| `src-tauri/src/api.rs` | AlwaysOn API and resumable upload |
| `src-tauri/src/connect.rs` | One-click sign-in. The other half is `src/lib/connectApp.ts` in the frontend repo |
| `src-tauri/src/tools.rs` | yt-dlp updates |
| `src-tauri/src/updates.rs` | App updates |
| `src-tauri/src/system.rs`, `process.rs` | What differs between the systems |
| `src/` | The window (React) |

Customer data is in `%LOCALAPPDATA%\gg.alwayson.importer` `~/Library/Application Support/gg.alwayson.importer` or `~/.local/share/gg.alwayson.importer`. The API key is in the Windows Credential Manager, or on Mac and Linux in the file `api-key` in that folder, readable only by the user (see `KeyStore` for the reason).
