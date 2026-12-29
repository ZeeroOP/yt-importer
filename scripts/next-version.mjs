// Decides what a push to main releases, from the conventional commits since
// the last release:
//   feat!: or BREAKING CHANGE   next major
//   feat:                       next minor
//   fix: perf: build(deps):     next patch
//   anything else               no release
// Prints `version=` and writes the release notes to the given file.
import { execFileSync } from "node:child_process";
import { appendFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const HEADER = /^(\w+)(?:\(([^)]*)\))?(!)?: (.+)$/;

/** `last` is like "1.2.3" or null; `messages` are full commit messages, newest first. */
export function plan(last, messages) {
  let level = 0;
  const notes = { feat: [], fix: [] };
  for (const message of messages) {
    const [header, ...body] = message.trim().split("\n");
    const match = HEADER.exec(header);
    if (!match) continue;
    const [, type, scope, bang, text] = match;
    const breaking = bang || body.some((l) => /^BREAKING[ -]CHANGE: /.test(l));
    const patch = type === "fix" || type === "perf" || (type === "build" && scope?.startsWith("deps"));
    level = Math.max(level, breaking ? 3 : type === "feat" ? 2 : patch ? 1 : 0);
    if (type === "feat") notes.feat.push(text);
    else if (type === "fix" || type === "perf") notes.fix.push(text);
  }
  if (!level) return null;

  let [major, minor, patch] = (last ?? "0.0.0").split(".").map(Number);
  if (!last) [major, minor, patch] = [1, 0, 0];
  else if (level === 3) [major, minor, patch] = [major + 1, 0, 0];
  else if (level === 2) [minor, patch] = [minor + 1, 0];
  else patch++;

  const section = (title, lines) => (lines.length ? `### ${title}\n\n${lines.map((l) => `- ${l[0].toUpperCase()}${l.slice(1)}`).join("\n")}\n` : "");
  const text = [section("New", notes.feat), section("Fixed", notes.fix)].filter(Boolean).join("\n");
  return { version: `${major}.${minor}.${patch}`, notes: text || "Maintenance update.\n" };
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
  const last = git("tag", "--merged", "HEAD", "--list", "v*").split("\n").filter((t) => /^v\d+\.\d+\.\d+$/.test(t))
    .sort((a, b) => a.localeCompare(b, "en", { numeric: true })).pop();
  const log = git("log", "--format=%B%x00", last ? `${last}..HEAD` : "HEAD");
  const next = plan(last?.slice(1) ?? null, log.split("\0").filter((m) => m.trim()));
  console.log(next ? `${last ?? "first release"} -> v${next.version}` : "nothing to release");
  if (next) writeFileSync(process.argv[2] ?? "notes.md", next.notes);
  if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `version=${next?.version ?? ""}\n`);
}
