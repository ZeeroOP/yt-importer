import assert from "node:assert/strict";
import { test } from "node:test";
import { plan } from "./next-version.mjs";

const version = (last, ...messages) => plan(last, messages)?.version ?? null;

test("version follows the commits", () => {
  assert.equal(version(null, "feat: import playlists"), "1.0.0");
  assert.equal(version("1.4.2", "fix: resume uploads"), "1.4.3");
  assert.equal(version("1.4.2", "docs: readme", "feat(ui): search", "fix: typo"), "1.5.0");
  assert.equal(version("1.4.2", "feat!: new account system"), "2.0.0");
  assert.equal(version("1.4.2", "fix: x\n\nBREAKING CHANGE: y"), "2.0.0");
  assert.equal(version("1.9.9", "build(deps): bump tauri"), "1.9.10");
});

test("no release without a visible change", () => {
  assert.equal(version("1.4.2", "docs: readme", "chore: tidy", "ci: cache", "Merge branch 'x'"), null);
  assert.equal(version("1.4.2"), null);
});

test("notes are for customers", () => {
  const { notes } = plan("1.0.0", ["feat: import whole channels", "fix(queue): keep the order", "chore: tidy"]);
  assert.equal(notes, "### New\n\n- Import whole channels\n\n### Fixed\n\n- Keep the order\n");
});
