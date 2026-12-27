import assert from "node:assert/strict";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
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
// Check declared identities independently of directory names. A copied
// canonical procedure under a new name is also a second source of truth.
const reserved = new Set([...names, "l-make-release"]);
function registration(path) {
  const text = regular(path)
    .replace(/^\uFEFF/, "")
    .replaceAll("\r\n", "\n");
  const header = /^---\n([\s\S]*?)\n---[ \t]*(?:\n|$)/.exec(text);
  const declarations = [
    ...(header?.[1] ?? "").matchAll(
      /^[ \t]*["']?name["']?[ \t]*:[ \t]*([^\n]*)/gm,
    ),
  ];
  assert(declarations.length <= 1, "ambiguous name: " + path);
  const name = declarations[0]?.[1]
    .replace(/\s+#.*$/, "")
    .trim()
    .replace(/^["']|["']$/g, "");
  return {
    name,
    procedure: text
      .slice(header?.[0].length ?? 0)
      .trim()
      .replace(/\s+/g, " "),
  };
}
const canonical = new Map();
for (const name of names) {
  const path = `.agents/skills/${name}/SKILL.md`;
  const { procedure } = registration(path);
  assert(
    procedure && !canonical.has(procedure),
    "duplicate procedure: " + path,
  );
  canonical.set(procedure, path);
}
function inspect(dir, client) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    assert(!entry.isSymbolicLink(), "unverifiable skill link: " + path);
    if (entry.isDirectory()) inspect(path, client);
    else if (entry.name.toUpperCase() === "SKILL.MD") {
      const { name, procedure } = registration(path);
      if (reserved.has(name)) {
        assert(
          client !== ".codex" &&
            !(client === ".agents" && name === "l-make-release"),
          path,
        );
        assert.equal(
          path,
          `${client}/skills/${name}/SKILL.md`,
          "duplicate registration: " + path,
        );
      }
      if (canonical.has(procedure))
        assert.equal(
          path,
          canonical.get(procedure),
          "duplicate procedure: " + path,
        );
    }
  }
}
for (const client of [".agents", ".claude", ".grok", ".codex"]) {
  const dir = join(client, "skills");
  for (const part of [client, dir])
    assert(!lstatSync(part, { throwIfNoEntry: false })?.isSymbolicLink(), part);
  if (existsSync(dir)) inspect(dir, client);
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
