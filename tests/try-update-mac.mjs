import { execFileSync, spawn } from "node:child_process";
import { createServer } from "node:http";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
const bad = process.argv[2] === "tampered";
const app = "/Applications/AlwaysOn Importer.app", dir = mkdtempSync(join(tmpdir(), "upd-"));
const sh = (c) => { try { return execFileSync("bash", ["-c", c], { encoding: "utf8" }).trim(); } catch (e) { return `${e.stdout ?? ""}`.trim(); } };
sh(`rm -rf "${app}"; cp -R "try/0.0.1.app" "${app}"`);
const version = () => sh(`defaults read "${app}/Contents/Info.plist" CFBundleShortVersionString`);
const pids = () => sh(`pgrep -f "AlwaysOn Importer.app/Contents/MacOS"`).split("\n").filter(Boolean).join();
const t = Date.now(), log = (...a) => console.log(((Date.now() - t) / 1000).toFixed(1), ...a);
const srv = createServer((q, r) => {
  log("asked", q.url);
  if (q.url === "/latest.json") {
    const u = { signature: readFileSync("try/0.0.2.tar.gz.sig", "utf8").trim(), url: "http://127.0.0.1:9378/app.tar.gz" };
    return r.setHeader("content-type", "application/json").end(JSON.stringify({ version: "0.0.2", notes: "x", pub_date: new Date().toISOString(), platforms: { "darwin-aarch64": u, "darwin-x86_64": u } }));
  }
  const f = readFileSync("try/0.0.2.tar.gz"); if (bad) f[f.length >> 1] ^= 1;
  r.setHeader("content-length", f.length).end(f);
});
await new Promise((r) => srv.listen(9378, "127.0.0.1", r));
spawn(`${app}/Contents/MacOS/alwayson-importer`, { env: { ...process.env, ALWAYSON_DATA_DIR: dir }, stdio: "inherit", detached: true }).unref();
await new Promise((r) => setTimeout(r, 1500));
const first = pids(); log("started", version(), first);
for (let i = 0; i < 40; i++) { await new Promise((r) => setTimeout(r, 1000)); if (version() === "0.0.2" && pids() && pids() !== first) break; }
await new Promise((r) => setTimeout(r, 4000));
const ok = bad ? version() === "0.0.1" && pids() === first : version() === "0.0.2" && pids() && pids() !== first;
log("now", version(), pids(), sh(`codesign --verify --deep --strict "${app}" && echo signature ok`));
console.log(`::notice title=update ${bad ? "tampered" : ""}::${ok ? "PASS" : "FAIL"} ${version()} first=${first} now=${pids()}`);
if (!bad) sh(`screencapture -x try/shot-updated.png`);
sh(`pkill -f "AlwaysOn Importer.app/Contents/MacOS"`); srv.close(); srv.closeAllConnections();
process.exit(ok ? 0 : 1);
