// Puts the programs the app ships with into src-tauri/tools:
//   yt-dlp    the newest nightly build (the app keeps it current afterwards)
//   ffmpeg    pinned in tools.json, joins video and audio
//   qjs.exe   pinned in tools.json, runs YouTube's JavaScript for yt-dlp
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { cp, mkdir, mkdtemp, readFile, readdir, rename, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const pinned = JSON.parse(await readFile(join(root, "scripts/tools.json"), "utf8"));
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
const unzip = (zip, dir) => execFileSync(join(process.env.SystemRoot, "System32", "tar.exe"), ["-xf", zip, "-C", dir]);

const temp = await mkdtemp(join(tmpdir(), "tools-"));
const out = join(temp, "tools");
try {
  await Promise.all(["yt-dlp", "ffmpeg"].map((d) => mkdir(join(out, d), { recursive: true })));
  await mkdir(join(temp, "ff"));

  const version = (await get(`${NIGHTLY}/latest`)).url.split("/").pop();
  const sums = await (await get(`${NIGHTLY}/download/${version}/SHA2-256SUMS`)).text();
  const sum = sums.split("\n").map((l) => l.trim().split(/\s+\*?/)).find(([, name]) => name === "yt-dlp_win.zip")?.[0];
  if (!sum) throw new Error(`no checksum for yt-dlp ${version}`);

  await Promise.all([
    download(`${NIGHTLY}/download/${version}/yt-dlp_win.zip`, sum, join(temp, "yt.zip")),
    download(pinned.ffmpeg.url, pinned.ffmpeg.sha256, join(temp, "ff.zip")),
    download(pinned.quickjs.url, pinned.quickjs.sha256, join(out, "qjs.exe")),
  ]);
  unzip(join(temp, "yt.zip"), join(out, "yt-dlp"));
  await writeFile(join(out, "yt-dlp.version"), `${version}\n`);

  unzip(join(temp, "ff.zip"), join(temp, "ff"));
  const [build] = await readdir(join(temp, "ff"));
  const bin = join(temp, "ff", build, "bin");
  for (const file of await readdir(bin)) {
    if (file !== "ffplay.exe") await cp(join(bin, file), join(out, "ffmpeg", file));
  }
  await cp(join(temp, "ff", build, "LICENSE.txt"), join(out, "ffmpeg", "LICENSE.txt"));
  await cp(join(root, "THIRD_PARTY.md"), join(out, "THIRD_PARTY.md"));

  const target = join(root, "src-tauri/tools");
  await rm(target, { recursive: true, force: true });
  await rename(out, target).catch(() => cp(out, target, { recursive: true }));

  // A broken download must fail the build, not the customer.
  for (const [exe, arg] of [["yt-dlp/yt-dlp.exe", "--version"], ["ffmpeg/ffmpeg.exe", "-version"], ["ffmpeg/ffprobe.exe", "-version"], ["qjs.exe", "--version"]]) {
    console.log(exe, execFileSync(join(target, exe), [arg], { encoding: "utf8" }).split("\n")[0].trim());
  }
} finally {
  await rm(temp, { recursive: true, force: true });
}
