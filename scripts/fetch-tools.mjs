// Puts the programs the app ships with into src-tauri/tools:
//   yt-dlp    the newest nightly build (the app keeps it current afterwards)
//   ffmpeg    joins video and audio. Windows: pinned in tools.json.
//             Mac and Linux: built from source by build-ffmpeg.sh
//   qjs       pinned in tools.json, runs YouTube's JavaScript for yt-dlp
// On a Mac everything runs on both Apple and Intel chips.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { chmod, cp, mkdir, mkdtemp, readFile, readdir, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const pinned = JSON.parse(await readFile(join(root, "scripts/tools.json"), "utf8"));
const mac = process.platform === "darwin";
const linux = process.platform === "linux";
const YTDLP = mac ? "yt-dlp_macos.zip" : linux ? "yt-dlp_linux.zip" : "yt-dlp_win.zip";
const NIGHTLY = "https://github.com/yt-dlp/yt-dlp-nightly-builds/releases";

async function get(url) {
  for (let attempt = 1; ; attempt++) {
    try {
      const res = await fetch(url);
      if (!res.ok) throw new Error(`${res.status} for ${url}`);
      return res;
    } catch (err) {
      if (attempt === 4) throw err;
      await new Promise((r) => setTimeout(r, attempt * 3000));
    }
  }
}

async function download(url, sha256, file) {
  const data = Buffer.from(await (await get(url)).arrayBuffer());
  const got = createHash("sha256").update(data).digest("hex");
  if (got !== sha256) throw new Error(`${url}\nexpected ${sha256}\ngot      ${got}`);
  await writeFile(file, data);
}

// Windows' own tar reads zip files. The one from Git Bash does not.
const unzip = (zip, dir) => mac ? execFileSync("ditto", ["-xk", zip, dir]) : linux ? execFileSync("unzip", ["-q", zip, "-d", dir]) : execFileSync(join(process.env.SystemRoot, "System32", "tar.exe"), ["-xf", zip, "-C", dir]);

const temp = await mkdtemp(join(tmpdir(), "tools-"));
const out = join(temp, "tools");
try {
  await Promise.all(["yt-dlp", "ffmpeg"].map((d) => mkdir(join(out, d), { recursive: true })));
  await mkdir(join(temp, "ff"));

  const version = (await get(`${NIGHTLY}/latest`)).url.split("/").pop();
  const sums = await (await get(`${NIGHTLY}/download/${version}/SHA2-256SUMS`)).text();
  const sum = sums.split("\n").map((l) => l.trim().split(/\s+\*?/)).find(([, name]) => name === YTDLP)?.[0];
  if (!sum) throw new Error(`no checksum for yt-dlp ${version}`);

  await Promise.all([
    download(`${NIGHTLY}/download/${version}/${YTDLP}`, sum, join(temp, "yt.zip")),
    mac ? macPrograms() : linux ? linuxPrograms() : windowsPrograms(),
  ]);
  // Not at the same time: it takes minutes and blocks this script, and a
  // download that waits longer than five minutes fails.
  if (mac || linux) await builtFfmpeg();
  unzip(join(temp, "yt.zip"), join(out, "yt-dlp"));
  // See ARCHIVE in src-tauri/src/tools.rs.
  if (linux) await cp(join(temp, "yt.zip"), join(out, "yt-dlp.zip"));
  await writeFile(join(out, "yt-dlp.version"), `${version}\n`);

  await cp(join(root, "THIRD_PARTY.md"), join(out, "THIRD_PARTY.md"));

  const target = join(root, "src-tauri/tools");
  await rm(target, { recursive: true, force: true });
  await rename(out, target).catch(() => cp(out, target, { recursive: true }));

  // A broken download must fail the build, not the customer.
  const programs = mac || linux ? [mac ? "yt-dlp/yt-dlp_macos" : "yt-dlp/yt-dlp_linux", "ffmpeg/ffmpeg", "ffmpeg/ffprobe", "qjs"] : ["yt-dlp/yt-dlp.exe", "ffmpeg/ffmpeg.exe", "ffmpeg/ffprobe.exe", "qjs.exe"];
  for (const exe of programs) {
    const arg = exe.startsWith("ffmpeg/") ? "-version" : "--version";
    if (mac) console.log(execFileSync("lipo", ["-archs", join(target, exe)], { encoding: "utf8" }).trim());
    console.log(exe, execFileSync(join(target, exe), [arg], { encoding: "utf8" }).split("\n")[0].trim());
  }
  if (linux) await rm(join(target, "yt-dlp"), { recursive: true });
} finally {
  await rm(temp, { recursive: true, force: true });
}

async function windowsPrograms() {
  await Promise.all([
    download(pinned.ffmpeg.url, pinned.ffmpeg.sha256, join(temp, "ff.zip")),
    download(pinned.quickjs.url, pinned.quickjs.sha256, join(out, "qjs.exe")),
  ]);
  unzip(join(temp, "ff.zip"), join(temp, "ff"));
  const [build] = await readdir(join(temp, "ff"));
  const bin = join(temp, "ff", build, "bin");
  for (const file of await readdir(bin)) {
    if (file !== "ffplay.exe") await cp(join(bin, file), join(out, "ffmpeg", file));
  }
  await cp(join(temp, "ff", build, "LICENSE.txt"), join(out, "ffmpeg", "LICENSE.txt"));
}

async function macPrograms() {
  const chips = Object.entries(pinned["quickjs-mac"]);
  await Promise.all(chips.map(([chip, { url, sha256 }]) => download(url, sha256, join(temp, `qjs-${chip}`))));
  const qjs = join(out, "qjs");
  execFileSync("lipo", ["-create", ...chips.map(([chip]) => join(temp, `qjs-${chip}`)), "-output", qjs]);
  await chmod(qjs, 0o755);
  // Free signing without an identity. Apple chips run nothing without it.
  execFileSync("codesign", ["--force", "--sign", "-", qjs], { stdio: "inherit" });
}

async function linuxPrograms() {
  const { url, sha256 } = pinned["quickjs-linux"];
  await download(url, sha256, join(out, "qjs"));
  await chmod(join(out, "qjs"), 0o755);
}

/** Slow, so the result is kept (and cached by the release workflow). */
async function builtFfmpeg() {
  const built = join(root, `.cache/ffmpeg-${process.platform}`);
  if (!existsSync(join(built, "ffprobe"))) execFileSync("bash", [join(root, "scripts/build-ffmpeg.sh"), built], { stdio: "inherit" });
  await cp(built, join(out, "ffmpeg"), { recursive: true });
}
