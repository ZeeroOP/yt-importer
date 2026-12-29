// Checks the built Mac app: node tests/mac.mjs "<path>/AlwaysOn Importer.app"
// The window cannot be driven here like on Windows (tests/app.mjs), so this
// starts the app with a sign-in and a downloaded video already in place.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { KEY, start } from "./server.mjs";

const app = process.argv[2];
const media = fileURLToPath(new URL("media/", import.meta.url));
const tools = join(app, "Contents/Resources/tools");
const program = join(app, "Contents/MacOS/alwayson-importer");
const run = (...args) => execFileSync(args[0], args.slice(1), { encoding: "utf8" });
const dir = mkdtempSync(join(tmpdir(), "importer-test-"));

const both = (file) => assert.deepEqual(run("lipo", "-archs", file).trim().split(" ").sort(), ["arm64", "x86_64"], file);
[program, join(tools, "qjs"), join(tools, "ffmpeg/ffmpeg"), join(tools, "ffmpeg/ffprobe"), join(tools, "yt-dlp/yt-dlp_macos")].forEach(both);
run("codesign", "--verify", "--deep", "--strict", app);
console.log("runs on Apple and Intel chips, signature intact");

// What yt-dlp asks FFmpeg for, with the small build that comes with the app.
for (const [video, audio, out, codecs] of [["h264.mp4", "aac.m4a", "a.mp4", ["h264", "aac"]], ["vp9.webm", "opus.webm", "b.mkv", ["vp9", "opus"]], ["vp9.webm", "aac.m4a", "c.mp4", ["vp9", "aac"]]]) {
  const file = join(dir, out);
  run(join(tools, "ffmpeg/ffmpeg"), "-v", "error", "-i", join(media, video), "-i", join(media, audio), "-c", "copy", "-map", "0:v:0", "-map", "1:a:0", "-movflags", "+faststart", file);
  const { streams } = JSON.parse(run(join(tools, "ffmpeg/ffprobe"), "-v", "error", "-show_streams", "-of", "json", file));
  assert.deepEqual(streams.map((s) => s.codec_name), codecs);
}
console.log("joins video and audio");
console.log(run(join(tools, "yt-dlp/yt-dlp_macos"), "--version").trim());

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

const child = spawn(program, { env: { ...process.env, ALWAYSON_SITE: "http://test.invalid", ALWAYSON_API: api, ALWAYSON_DATA_DIR: data, ALWAYSON_NO_UPDATE: "1" }, stdio: ["ignore", "inherit", "inherit"] });
const queue = () => JSON.parse(readFileSync(join(data, "queue.json"), "utf8")).items;
try {
  for (let i = 0; i < 60 && !finished.length; i++) await new Promise((r) => setTimeout(r, 1000));
  assert.equal(finished.length, 1, "the video was uploaded");
  assert.deepEqual(finished[0].data, readFileSync(join(dir, "a.mp4")));
  assert.equal(finished[0].file_name, "Me at the zoo [jNQXAC9IVRw].mp4");
  console.log("uploads");

  // YouTube often refuses data centers, so this only has to end in a clear state.
  let second;
  for (let i = 0; i < 60; i++) {
    second = queue().find((i) => i.id === "aqz-KE-bpKQ");
    if (second.label || second.error || second.status === "done") break;
    await new Promise((r) => setTimeout(r, 1000));
  }
  const answer = `YouTube: ${second.status} ${second.label} ${second.error?.message ?? ""}`;
  // Notices can be read on GitHub without opening the log.
  console.log(process.env.GITHUB_ACTIONS ? `::notice title=Mac app::${answer}` : answer);
  if (process.env.SHOT) execFileSync("screencapture", ["-x", process.env.SHOT]);
  assert.ok(second.label || second.error || second.status === "waiting", "yt-dlp answered");
  assert.equal(child.exitCode, null, "still running");

  const helpers = () => run("ps", "-axo", "pid,command").split("\n").filter((l) => l.includes(tools) || l.includes(dir) || l.includes("caffeinate -i -w"));
  child.kill();
  await new Promise((r) => setTimeout(r, 5000));
  assert.deepEqual(helpers(), [], "nothing is left running");
  console.log("PASS");
} finally {
  child.kill("SIGKILL");
  http.close();
  http.closeAllConnections();
  rmSync(dir, { recursive: true, force: true });
}
