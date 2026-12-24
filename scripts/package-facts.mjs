// Admitted npm integrity and native-binary digests for the audited zfb tuple.
// `--refresh` rewrites scripts/lib/package-facts.json from `npm pack` of the
// exact contract versions; `--check` (the default) re-derives the facts and
// requires a byte-identical file, then confirms the app lockfile pins those
// integrities and the installed host carrier matches its admitted digest.
// The macOS release and package scripts verify the bundled darwin-arm64
// binary against this file, so it must change only with an audited bump.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  createReadStream,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { NATIVE_CARRIERS, RUNTIME_DEPENDENCIES } from "./lib/toolchain-contract.mjs";

const repoRoot = dirname(dirname(fileURLToPath(import.meta.url)));
const appRoot = join(repoRoot, "app");
export const PACKAGE_FACTS_PATH = join(repoRoot, "scripts", "lib", "package-facts.json");

const packageNames = Object.keys(RUNTIME_DEPENDENCIES).filter((name) => name.startsWith("@takazudo/"));
// Fact keys are the published package suffixes (e.g. linux-x64-gnu).
const carriers = Object.values(NATIVE_CARRIERS).map((name) => [
  name.replace("@takazudo/zfb-", ""),
  name,
  name.includes("win32") ? "zfb.exe" : "zfb",
]);

async function sha256(path) {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest("hex");
}

function versionOf(name) {
  const version = RUNTIME_DEPENDENCIES[name] ?? RUNTIME_DEPENDENCIES["@takazudo/zfb"];
  if (!version) throw new Error(`no audited version for ${name}`);
  return version;
}

export async function collectPackageFacts() {
  const requested = [...packageNames, ...carriers.map(([, name]) => name)].map((name) => [name, versionOf(name)]);
  const packDir = mkdtempSync(join(tmpdir(), "ccresdoc-package-facts-"));
  try {
    const packed = spawnSync("npm", [
      "pack",
      ...requested.map(([name, version]) => `${name}@${version}`),
      "--json",
      "--ignore-scripts",
      "--pack-destination",
      packDir,
    ], { cwd: packDir, encoding: "utf8", maxBuffer: 20 * 1024 * 1024 });
    if (packed.error) throw packed.error;
    if (packed.status !== 0) throw new Error(`npm pack failed (${packed.status})\n${packed.stdout}${packed.stderr}`);

    const recordByName = new Map(JSON.parse(packed.stdout).map((record) => [record.name, record]));
    const record = (name) => {
      const found = recordByName.get(name);
      if (!found || found.version !== versionOf(name)) throw new Error(`missing npm pack record for ${name}@${versionOf(name)}`);
      return found;
    };

    const packages = {};
    for (const name of packageNames) {
      const { version, integrity } = record(name);
      packages[name] = { version, integrity };
    }

    const nativeCarriers = {};
    for (const [platform, name, binaryName] of carriers) {
      const packedCarrier = record(name);
      const binary = packedCarrier.files.find((file) => file.path === binaryName);
      if (!binary) throw new Error(`${name}@${packedCarrier.version} does not contain ${binaryName}`);
      const extractDir = join(packDir, platform);
      mkdirSync(extractDir);
      const extracted = spawnSync("tar", ["-xzf", join(packDir, packedCarrier.filename), "-C", extractDir, `package/${binaryName}`], { encoding: "utf8" });
      if (extracted.error) throw extracted.error;
      if (extracted.status !== 0) throw new Error(`tar extraction failed for ${name}\n${extracted.stdout}${extracted.stderr}`);
      const binaryPath = join(extractDir, "package", binaryName);
      if (statSync(binaryPath).size !== binary.size) throw new Error(`${name} binary size changed during extraction`);
      nativeCarriers[platform] = {
        package: `${name}@${packedCarrier.version}`,
        integrity: packedCarrier.integrity,
        relativePath: `node_modules/${name}/${binaryName}`,
        archiveMode: (binary.mode & 0o777).toString(8).padStart(4, "0"),
        sizeBytes: binary.size,
        sha256: await sha256(binaryPath),
      };
    }
    return { packages, nativeCarriers };
  } finally {
    rmSync(packDir, { recursive: true, force: true });
  }
}

async function checkInstalledHostCarrier(facts) {
  const lockfile = readFileSync(join(appRoot, "pnpm-lock.yaml"), "utf8");
  for (const fact of [...Object.values(facts.packages), ...Object.values(facts.nativeCarriers)]) {
    assert.ok(lockfile.includes(fact.integrity), `app lockfile pins ${fact.integrity}`);
  }
  const hostKey = `${process.platform}-${process.arch}`;
  const platform = carriers.find(([, name]) => name === NATIVE_CARRIERS[hostKey])?.[0];
  assert.ok(platform, `supported native carrier for ${hostKey}`);
  const fact = facts.nativeCarriers[platform];
  const binary = join(appRoot, fact.relativePath);
  assert.ok(existsSync(binary), `installed host carrier ${binary} (run pnpm --dir app install --frozen-lockfile)`);
  if (process.platform !== "win32") assert.notEqual(statSync(binary).mode & 0o111, 0, "native binary executable mode");
  assert.equal(statSync(binary).size, fact.sizeBytes, "installed native binary size");
  assert.equal(await sha256(binary), fact.sha256, "installed native binary hash");
}

const mode = process.argv[2] ?? "--check";
if (!["--check", "--refresh"].includes(mode)) throw new Error("usage: package-facts.mjs [--check|--refresh]");
const serialized = `${JSON.stringify(await collectPackageFacts(), null, 2)}\n`;
if (mode === "--refresh") {
  writeFileSync(PACKAGE_FACTS_PATH, serialized);
  console.log(`refreshed ${PACKAGE_FACTS_PATH}`);
} else {
  assert.equal(readFileSync(PACKAGE_FACTS_PATH, "utf8"), serialized, "package facts drifted from npm; run with --refresh after an audited bump");
  await checkInstalledHostCarrier(JSON.parse(serialized));
  console.log("package facts match npm, the app lockfile and the installed host carrier");
}
