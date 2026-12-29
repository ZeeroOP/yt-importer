// Drives the real app (npx tauri build --debug --no-bundle) against a stand-in
// for the AlwaysOn API, with real YouTube downloads:
//   npm run test:app
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { chromium } from "playwright-core";

const root = fileURLToPath(new URL("..", import.meta.url));
const exe = join(root, "src-tauri/target/debug/alwayson-importer.exe");
const shots = process.env.SHOTS;
const dir = mkdtempSync(join(tmpdir(), "importer-test-"));
if (shots) mkdirSync(shots, { recursive: true });

// The contract of backend/internal/api/upload_resumable.go.
const uploads = new Map();
const finished = [];
const server = { free: 50e9, offline: false, slow: 0, tier: "pro" };
const KEY = "00000000-0000-0000-0000-000000000000.testkey";
const http = createServer(async (req, res) => {
  const chunks = [];
  if (server.offline) return req.socket.destroy();
  try {
    for await (const c of req) {
      chunks.push(c);
      if (server.slow) await new Promise((r) => setTimeout(r, server.slow));
    }
  } catch {
    return; // the app was killed while sending
  }
  const body = Buffer.concat(chunks);
  const url = new URL(req.url, "http://x");
  const reply = (status, data, message = "ok") => res.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify({ success: status < 400, message, data }));
  if (req.headers["x-api-key"] !== KEY) return reply(401, null, "invalid API key");
  if (url.pathname === "/api/user/me") return reply(200, { id: "u", username: "tester", tier: server.tier, storage_used_bytes: 100e9 - server.free, storage_limit_bytes: 100e9 });
  const state = (u) => ({ upload_id: u.id, offset: u.data.length, size: u.size, chunk_size: 1 << 20 });
  if (req.method === "POST" && url.pathname === "/api/media/uploads") {
    const r = JSON.parse(body);
    let u = [...uploads.values()].find((u) => u.fingerprint === r.fingerprint && u.size === r.size);
    if (!u) uploads.set(`up${uploads.size}`, (u = { id: `up${uploads.size}`, data: Buffer.alloc(0), ...r }));
    return reply(200, state(u));
  }
  const u = uploads.get(url.pathname.split("/")[4]);
  if (!u) return reply(404, null, "upload not found or expired");
  if (req.method === "PATCH") {
    if (Number(url.searchParams.get("offset")) !== u.data.length) return reply(409, state(u), "wrong offset");
    u.data = Buffer.concat([u.data, body]);
    return reply(200, state(u));
  }
  if (req.method === "DELETE") return uploads.delete(u.id), reply(200, null);
  if (url.pathname.endsWith("/complete")) {
    uploads.delete(u.id);
    finished.push(u);
    return reply(200, { media_id: u.id, status: "pending" });
  }
  reply(200, state(u));
});
await new Promise((r) => http.listen(0, "127.0.0.1", r));
const api = `http://127.0.0.1:${http.address().port}`;

// Left over when an earlier run failed. Never the entry of the installed app.
const forget = () => {
  try {
    // cmdkey wants the quotes after the colon.
    execFileSync("cmdkey", ['/delete:"api-key.AlwaysOn Importer (http://test.invalid)"'], { stdio: "ignore", windowsVerbatimArguments: true });
  } catch {
    // there was none
  }
};
forget();

let child, browser, page;
const links = join(dir, "link.txt");
async function open() {
  child = spawn(exe, {
    env: { ...process.env, ALWAYSON_SITE: "http://test.invalid", ALWAYSON_API: api, ALWAYSON_DATA_DIR: join(dir, "data"), ALWAYSON_LINK_FILE: links, WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: "--remote-debugging-port=9377", WEBVIEW2_USER_DATA_FOLDER: join(dir, "webview") },
    stdio: ["ignore", "inherit", "inherit"],
  });
  for (let i = 0; ; i++) {
    try {
      browser = await chromium.connectOverCDP("http://127.0.0.1:9377");
      page = browser.contexts()[0].pages()[0];
      if (page) break;
    } catch (e) {
      if (i > 60) throw e;
    }
    await new Promise((r) => setTimeout(r, 500));
  }
  page.setDefaultTimeout(60_000);
  await page.waitForSelector("h1");
}
/** Like a crash or a power cut. */
async function crash() {
  await browser.close().catch(() => {});
  execFileSync("taskkill", ["/F", "/T", "/PID", String(child.pid)], { stdio: "ignore" });
  await new Promise((r) => setTimeout(r, 1500));
}
const shot = (name) => shots && page.screenshot({ path: join(shots, `${name}.png`) });
const paste = async (text) => {
  await page.getByLabel("YouTube links").fill("");
  await page.getByLabel("YouTube links").focus();
  await page.evaluate((t) => document.execCommand("insertText", false, t), text);
  await page.getByRole("button", { name: "Find videos" }).click();
};
const step = (name) => console.log(`${((performance.now() - began) / 1000).toFixed(0)}s`, name);
const began = performance.now();

try {
  await open();
  step("start");
  await shot("1-connect");

  // The website's own code answers, if the frontend repo is next to this one.
  const site = join(root, "../frontend/src/lib/connectApp.ts");
  if (existsSync(site)) {
    const { acceptUrl, declineUrl, readAppRequest } = await import(pathToFileURL(site));
    for (const decline of [true, false]) {
      rmSync(links, { force: true });
      await page.getByRole("button", { name: "Connect to AlwaysOn" }).click();
      await page.getByText("in your browser").waitFor();
      const request = readAppRequest(new URL(readFileSync(links, "utf8")).searchParams);
      assert.ok(request, "the site accepts the link of the app");
      const res = await fetch(decline ? declineUrl(request) : await acceptUrl(request, KEY), { redirect: "manual" });
      assert.equal(res.headers.get("location"), `http://test.invalid/connect-app?done=${decline ? "denied" : "ok"}`);
    }
  } else {
    await page.getByText("Connect with a key").click();
    await page.getByLabel("API key").fill("wrong.key");
    await page.getByRole("button", { name: "Connect", exact: true }).click();
    await page.getByText("This key doesn't work").waitFor();
    await page.getByLabel("API key").fill(KEY);
    await page.getByRole("button", { name: "Connect", exact: true }).click();
  }
  await page.getByText("What do you want to import?").waitFor();
  await page.getByText("tester").waitFor();
  step("connected");
  await shot("2-empty");

  await paste("no link in here");
  await page.getByText("There's no YouTube link").waitFor();
  await paste("https://www.twitch.tv/videos/1");
  await page.getByText("Twitch and Kick links work directly").waitFor();
  step("bad links explained");

  await paste("https://www.youtube.com/playlist?list=PL6B3937A5D230E335");
  await page.getByRole("heading", { name: /Blender Open Movies/ }).waitFor();
  const rows = page.locator("main, section").getByRole("listitem");
  assert.ok((await rows.count()) > 10);
  await page.waitForTimeout(1500);
  await shot("3-playlist");
  await page.getByLabel("Search titles").fill("wing it");
  await page.getByText("Select all results").waitFor();
  await page.getByRole("button", { name: "Back" }).click();
  step("playlist listed");

  // One video link from a playlist, one that does not exist, one tiny video.
  await paste("look: https://www.youtube.com/watch?v=jNQXAC9IVRw&list=PL6B3937A5D230E335 https://youtu.be/aaaaaaaaaaa");
  await page.getByText("One link didn't work").waitFor();
  await page.getByText("no longer available").waitFor();
  await page.getByText("This link is part of a playlist").waitFor();
  await shot("4-links");
  await page.getByRole("button", { name: "Import 1 video" }).click();
  await page.getByText("In your library").waitFor({ timeout: 90_000 });
  await page.getByText("All done, 1 video imported").waitFor();
  await shot("5-done");
  assert.equal(finished.length, 1);
  assert.equal(finished[0].title, "Me at the zoo");
  assert.equal(finished[0].file_name, "Me at the zoo [jNQXAC9IVRw].mp4");
  check(finished[0], (v, a) => assert.ok(v && a, "video and audio"));
  step("small video imported");

  if (process.argv.includes("--quick")) throw "quick";

  // A real 1080p60 video. The app dies during the upload and carries on.
  server.slow = 15;
  await paste("https://www.youtube.com/watch?v=aqz-KE-bpKQ");
  await page.getByRole("button", { name: "Import 1 video" }).click();
  await page.getByText(/Downloading \d+%/).waitFor({ timeout: 90_000 });
  await shot("6-downloading");
  await page.getByRole("button", { name: "Pause" }).click();
  await page.getByText("Paused, 1 video left").waitFor();
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByText("Importing, 1 video left").waitFor();
  // The X of the window asks first, and the import goes on without a window.
  execFileSync("taskkill", ["/PID", String(child.pid)], { stdio: "ignore" });
  await page.getByText("Your videos are still importing").waitFor();
  await shot("6b-close");
  await page.getByRole("button", { name: "Keep importing in background" }).click();
  await page.getByText("Your videos are still importing").waitFor({ state: "hidden" });
  step("runs in background");
  await page.getByText(/Uploading to AlwaysOn [1-9]\d?%/).waitFor({ timeout: 240_000 });
  await shot("7-uploading");
  await crash();
  const before = [...uploads.values()][0].data.length;
  assert.ok(before > 0);
  step(`crashed after ${(before / 1e6).toFixed(0)} MB`);
  server.slow = 0;
  server.offline = true;
  await open();
  await page.getByText("No connection").waitFor();
  await shot("8-offline");
  server.offline = false;
  await page.getByText("All done, 2 videos imported").waitFor({ timeout: 120_000 });
  assert.equal(finished.length, 2);
  check(finished[1], (v) => {
    assert.deepEqual([v.width, v.height, v.codec_name, v.r_frame_rate], [1920, 1080, "h264", "60/1"]);
  });
  step("1080p60 video resumed and imported");

  // Storage full, then space is made.
  server.free = 1000;
  await paste("https://youtu.be/jNQXAC9IVRw");
  await page.getByText("Imported before").waitFor();
  await page.getByLabel("Me at the zoo").check();
  await page.getByRole("button", { name: "Import 1 video" }).click();
  await page.getByText("doesn't fit in your AlwaysOn storage").or(page.getByText("doesn’t fit in your AlwaysOn storage")).waitFor();
  await shot("9-storage-full");
  server.free = 50e9;
  await page.getByRole("button", { name: "Try again" }).click();
  await page.getByText("All done").waitFor({ timeout: 90_000 });
  assert.equal(finished.length, 3);
  step("storage full handled");

  await page.getByRole("button", { name: "tester" }).click();
  await shot("10-account");
  await page.getByRole("button", { name: "Disconnect this app" }).click();
  await page.getByRole("button", { name: "Connect to AlwaysOn" }).waitFor();
  console.log("PASS");
} catch (e) {
  if (e === "quick") {
    await page.getByRole("button", { name: "tester" }).click();
    await page.getByRole("button", { name: "Disconnect this app" }).click();
    await page.getByRole("button", { name: "Connect to AlwaysOn" }).waitFor();
    console.log("PASS (quick)");
  } else {
    console.error(e);
    process.exitCode = 1;
    await shot("failed").catch(() => {});
    console.error(await page?.locator("body").innerText().catch(() => ""));
  }
} finally {
  await crash().catch(() => {});
  http.close();
  forget();
  rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 });
}

function check(upload, test) {
  const file = join(dir, "check.mp4");
  assert.equal(upload.data.length, upload.size);
  writeFileSync(file, upload.data);
  const out = execFileSync(join(root, "src-tauri/tools/ffmpeg/ffprobe.exe"), ["-v", "error", "-show_streams", "-of", "json", file], { encoding: "utf8" });
  const { streams } = JSON.parse(out);
  test(streams.find((s) => s.codec_type === "video"), streams.find((s) => s.codec_type === "audio"));
}
