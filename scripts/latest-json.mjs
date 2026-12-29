// Writes latest.json, which installed apps read to find updates.
import { readFileSync, writeFileSync } from "node:fs";

const [version, notes, signature, out] = process.argv.slice(2);
const url = `https://github.com/${process.env.GITHUB_REPOSITORY}/releases/download/v${version}/AlwaysOn-Importer-Setup.exe`;
writeFileSync(out, JSON.stringify({
  version,
  notes: readFileSync(notes, "utf8"),
  pub_date: new Date().toISOString(),
  platforms: { "windows-x86_64": { signature: readFileSync(signature, "utf8").trim(), url } },
}, null, 2));
