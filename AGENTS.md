# AlwaysOn Importer

App for Windows, Mac and Linux (Tauri 2, Rust, React) that imports YouTube videos into AlwaysOn. Read `README.md` first.

- **Ease of use comes first.** Customers are streamers, not developers. No setting without a good default, no error without the next step, never show yt-dlp's words outside "Details for support".
- Say "video", never "song" or "track".
- Commit messages decide releases and become the release notes (see README). Write `feat:` and `fix:` for customers.
- `connect.rs` and the frontend's `src/lib/connectApp.ts` must match. So must `api.rs` and the backend's `upload_resumable.go`.
- Anything that waits must end by itself when the reason is gone, and survive a restart of the app.
- Quality stops at 1080p60: streams are sent in 1080p60, larger files only cost storage.
- The Mac app is one file for both chips. Everything in `tools/` must be universal, `tests/built.mjs` checks it.
- The Linux app is an AppImage built on the oldest Ubuntu that GitHub offers. Start other programs with `process::command`, or they inherit its libraries.
- After changing the queue, downloads or sign-in, run `npm run test:app`.
