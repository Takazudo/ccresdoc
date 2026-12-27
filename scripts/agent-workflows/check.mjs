import assert from "node:assert/strict";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { parseWorkspace } from "../lib/dependency-contract.mjs";

const names = [
  "l-release",
  "l-release-audit",
  "l-release-recover",
  "l-zudo-bump",
  "l-deps-bump",
];
const write = process.argv.includes("--write");
function regular(path) {
  for (let part = path; part !== "."; part = dirname(part)) {
    if (existsSync(part)) assert(!lstatSync(part).isSymbolicLink(), part);
  }
  assert(lstatSync(path).isFile(), path);
  return readFileSync(path, "utf8");
}

for (const dir of [".", "app", "src-tauri", "crates"]) {
  const body = regular(join(dir, "AGENTS.md"));
  assert(body.startsWith("# ") && !/^@|\/CLAUDE\.md/m.test(body), dir);
  assert.equal(regular(join(dir, "CLAUDE.md")), "@AGENTS.md\n");
}
for (const dir of [".", "app"]) {
  const policy = parseWorkspace(regular(join(dir, "pnpm-workspace.yaml")));
  assert.equal(policy.minimumReleaseAge, 1440);
  assert.deepEqual(policy.exclude, ["@takazudo/*"]);
}
for (const name of [...names, "l-make-release"]) {
  const target = name === "l-make-release" ? "l-release" : name;
  const source = `.agents/skills/${target}/SKILL.md`;
  const body = regular(source);
  assert(body.startsWith(`---\nname: ${target}\n`), source);
  assert.match(body, /\n---\n\n[\s\S]{200}/);
  assert(regular("AGENTS.md").includes(source));
  assert(!existsSync(`.codex/skills/${name}`), name);
  if (name !== target) assert(!existsSync(`.agents/skills/${name}`));
  for (const client of [".claude", ".grok"]) {
    const path = `${client}/skills/${name}/SKILL.md`;
    const description = body.match(/^description: (.+)$/m)[1];
    const expected = `---
name: ${name}
description: ${description}
${target === "l-release-audit" ? "" : "disable-model-invocation: true\n"}---

Read and follow [${target}](../../../${source}) once
(repo root: \`${source}\`). Stop if missing or unreadable.
Forward all original arguments unchanged, including order, quoting and flags: $ARGUMENTS
`;
    if (write) {
      for (const part of [client, client + "/skills", dirname(path), path]) {
        assert(
          !lstatSync(part, { throwIfNoEntry: false })?.isSymbolicLink(),
          part,
        );
      }
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, expected);
    }
    assert.equal(regular(path), expected, path);
  }
}
console.log(
  "Verified 4 instruction scopes, 2 policies, 5 skills and 12 adapters",
);
