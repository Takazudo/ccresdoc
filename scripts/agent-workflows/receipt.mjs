import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import assert from "node:assert/strict";

async function digest(path) {
  const hash = createHash("sha256");
  for await (const bytes of createReadStream(path)) hash.update(bytes);
  return hash.digest("hex");
}

export async function verifyReceipt(
  receipt,
  release,
  artifact,
  checksum,
  dmgPath,
  checksumPath,
) {
  assert.match(
    receipt,
    /^[1-9]\d*:[1-9]\d*:[1-9]\d*:[a-f0-9]{64}:[a-f0-9]{64}$/,
  );
  assert.equal(
    receipt,
    [
      release,
      artifact,
      checksum,
      await digest(dmgPath),
      await digest(checksumPath),
    ].join(":"),
    "producer receipt mismatch",
  );
}

if (import.meta.main)
  await verifyReceipt(process.env.RECEIPT, ...process.argv.slice(2));
