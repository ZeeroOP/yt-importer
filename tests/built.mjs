// Checks the built app on Mac and Linux:
//   node tests/built.mjs "<path>/AlwaysOn Importer.app"
//   node tests/built.mjs <path>/AlwaysOn-Importer-Linux.AppImage
// The window cannot be driven here like on Windows (tests/app.mjs), so this
// starts the app with a sign-in and a downloaded video already in place.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, readlinkSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { KEY, start } from "./server.mjs";

const app = resolve(process.argv[2]);
const mac = process.platform === "darwin";
const media = fileURLToPath(new URL("media/", import.meta.url));
const run = (...args) => execFileSync(args[0], args.slice(1), { encoding: "utf8" });
const dir = mkdtempSync(join(tmpdir(), "importer-test-"));

let tools, program;
if (mac) {
  tools = join(app, "Contents/Resources/tools");
  program = join(app, "Contents/MacOS/alwayson-importer");
  for (const file of [program, join(tools, "qjs"), join(tools, "ffmpeg/ffmpeg"), join(tools, "ffmpeg/ffprobe"), join(tools, "yt-dlp/yt-dlp_macos")]) {
    assert.deepEqual(run("lipo", "-archs", file).trim().split(" ").sort(), ["arm64", "x86_64"], file);
  }
  run("codesign", "--verify", "--deep", "--strict", app);
  console.log("runs on Apple and Intel chips, signature intact");
} else {
  program = app;
  execFileSync(app, ["--appimage-extract"], { cwd: dir, stdio: "ignore" });
  const lib = join(dir, "squashfs-root/usr/lib");
  tools = join(lib, readdirSync(lib).find((f) => /importer/i.test(f)), "tools");
}
if (mac) console.log(run(join(tools, "yt-dlp/yt-dlp_macos"), "--version").trim());

// What yt-dlp asks FFmpeg for, with the small build that comes with the app.
for (const [video, audio, out, codecs] of [["h264.mp4", "aac.m4a", "a.mp4", ["h264", "aac"]], ["vp9.webm", "opus.webm", "b.mkv", ["vp9", "opus"]], ["vp9.webm", "aac.m4a", "c.mp4", ["vp9", "aac"]]]) {
  const file = join(dir, out);
  run(join(tools, "ffmpeg/ffmpeg"), "-v", "error", "-i", join(media, video), "-i", join(media, audio), "-c", "copy", "-map", "0:v:0", "-map", "1:a:0", "-movflags", "+faststart", file);
  const { streams } = JSON.parse(run(join(tools, "ffmpeg/ffprobe"), "-v", "error", "-show_streams", "-of", "json", file));
  assert.deepEqual(streams.map((s) => s.codec_name), codecs);
}
console.log("joins video and audio");

const { http, api, finished } = await start();
const data = join(dir, "data");
const file = join(data, "work/jNQXAC9IVRw/video.mp4");
mkdirSync(join(data, "work/jNQXAC9IVRw"), { recursive: true });
copyFileSync(join(dir, "a.mp4"), file);
writeFileSync(join(data, "api-key-http---test-invalid"), KEY);
const item = { duration: 2, quality: "1080p60", label: "", size: 1, error: null, tries: 0, fingerprint: "" };
writeFileSync(join(data, "queue.json"), JSON.stringify({
  items: [
    { ...item, id: "jNQXAC9IVRw", title: "Me at the zoo", status: "ready", file },
    { ...item, id: "aqz-KE-bpKQ", title: "Big Buck Bunny", status: "waiting", file: null },
  ],
  paused: false,
  history: [],
}));

// An AppImage starts the app as another program.
const programs = () => mac ? [] : readdirSync("/proc").filter((pid) => {
  try {
    return readlinkSync(`/proc/${pid}/exe`).endsWith("/usr/bin/alwayson-importer");
  } catch {
    return false; // not a process, or it has just ended
  }
});

const log = [];
const child = spawn(program, { env: { ...process.env, ALWAYSON_SITE: "http://test.invalid", ALWAYSON_API: api, ALWAYSON_DATA_DIR: data, ALWAYSON_NO_UPDATE: "1" }, stdio: ["ignore", "pipe", "pipe"] });
for (const out of [child.stdout, child.stderr]) out.on("data", (d) => log.push(d.toString()));
const queue = () => JSON.parse(readFileSync(join(data, "queue.json"), "utf8")).items;
try {
  for (let i = 0; i < 60 && !finished.length; i++) await new Promise((r) => setTimeout(r, 1000));
  assert.equal(finished.length, 1, "the video was uploaded");
  assert.deepEqual(finished[0].data, readFileSync(join(dir, "a.mp4")));
  assert.equal(finished[0].file_name, "Me at the zoo [jNQXAC9IVRw].mp4");
  console.log("uploads");

  // YouTube often refuses data centers, so this only has to end in a clear state.
  let second;
  for (let i = 0; i < 180; i++) {
    second = queue().find((i) => i.id === "aqz-KE-bpKQ");
    if (second.label || second.error || second.status === "done") break;
    await new Promise((r) => setTimeout(r, 1000));
  }
  const answer = `YouTube: ${second.status} ${second.label} ${second.error?.message ?? ""}`;
  // Notices can be read on GitHub without opening the log.
  console.log(process.env.GITHUB_ACTIONS ? `::notice title=${process.env.NAME ?? "Mac"}::${answer}` : answer);
  if (process.env.SHOT) run(...(mac ? ["screencapture", "-x"] : ["import", "-window", "root"]), process.env.SHOT);
  assert.ok(second.label || second.error || second.status === "waiting", "yt-dlp answered");
  assert.equal(child.exitCode, null, "still running");
  // It reached GitHub, so secure connections work on this system.
  assert.ok(!log.join("").includes("yt-dlp update:"), "looked for a newer yt-dlp");

  const helpers = () => run("ps", "-axo", "pid,command").split("\n").filter((l) => l.includes("/yt-dlp_") || l.includes(`${dir}/`) || l.includes(mac ? "caffeinate -i -w" : "tail -f /dev/null --pid"));
  if (!mac) assert.equal(programs().length, 1);
  if (mac) child.kill();
  else process.kill(Number(programs()[0]));
  await new Promise((r) => setTimeout(r, 5000));
  assert.deepEqual([...helpers(), ...programs()], [], "nothing is left running");
  console.log("PASS");
} finally {
  child.kill("SIGKILL");
  for (const pid of programs()) process.kill(Number(pid), "SIGKILL");
  console.log(log.join("").slice(-3000));
  http.close();
  http.closeAllConnections();
  rmSync(dir, { recursive: true, force: true });
}
