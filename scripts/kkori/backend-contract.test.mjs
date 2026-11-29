import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { prepareAttestation } from "./issuer.mjs";
import {
  kkoriHash, encodeCertificate, decodeCertificate, certificateSummary,
} from "../../packages/core/dist/adapters/kkori/codec.js";

test("Postgres worker output preserves its contract through JavaScript issuance", async () => {
  // Produced by kkori-server's real Postgres test, which also compares its
  // newly generated output to this vector. No independently copied fake report.
  const { certificate, manifest, rawArtifact } = JSON.parse(await readFile(
    new URL("../../contracts/kkori-v1/backend-vector.json", import.meta.url), "utf8"));
  for (const part of ["scope", "policy", "config", "evidence"]) {
    assert.equal(await kkoriHash(part, part === "evidence" ? manifest : manifest[part]), certificate[`${part}Hash`]);
  }
  assert.deepEqual(decodeCertificate(encodeCertificate(certificate)), certificate);
  assert.deepEqual(certificateSummary(certificate), manifest.summary);
  const raw = new TextEncoder().encode(rawArtifact.bodyUtf8);
  assert.equal(raw.byteLength, rawArtifact.bytes);
  assert.equal(`0x${createHash("sha256").update(raw).digest("hex")}`, rawArtifact.hash);
  const prepared = await prepareAttestation({
    certificate, evidence: manifest,
    attester: "0x9885ef191179d53fe51ea73fa741be72cbe71704",
    nowSec: certificate.windowEnd, expirationTimeSec: certificate.windowEnd + 3600,
    fetchArtifact: async artifact => {
      assert.equal(artifact.hash, rawArtifact.hash);
      assert.equal(artifact.bytes, rawArtifact.bytes);
      return raw;
    },
  });
  assert.equal(prepared.operation, "attest");
  assert.equal(prepared.chainId, 91342);
  assert.equal(prepared.to, "0x4200000000000000000000000000000000000021");
});
