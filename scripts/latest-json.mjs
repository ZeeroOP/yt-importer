// Writes latest.json, which installed apps read to find updates:
//   node scripts/latest-json.mjs <version> <notes file> <folder with the release files>
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [version, notes, dir] = process.argv.slice(2);
const update = (file) => ({
  signature: readFileSync(join(dir, `${file}.sig`), "utf8").trim(),
  url: `https://github.com/${process.env.GITHUB_REPOSITORY}/releases/download/v${version}/${file}`,
});
const windows = update("AlwaysOn-Importer-Setup.exe");
const mac = update("AlwaysOn-Importer-Mac.app.tar.gz");
const linux = update("AlwaysOn-Importer-Linux.AppImage");
writeFileSync(join(dir, "latest.json"), JSON.stringify({
  version,
  notes: readFileSync(notes, "utf8"),
  pub_date: new Date().toISOString(),
  platforms: { "windows-x86_64": windows, "darwin-aarch64": mac, "darwin-x86_64": mac, "linux-x86_64": linux },
}, null, 2));
