import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { prepareRegistration, prepareAttestation, prepareRevocation, submitPrepared, inspectReceipt } from "./issuer.mjs";
import { KKORI_SCHEMA, ZERO_ADDRESS, ZERO_HASH, schemaUid, encodeCertificate, certificateSummary, kkoriHash } from "../../packages/core/dist/adapters/kkori/codec.js";

const issuer = "0x1111111111111111111111111111111111111111";
const token = "0x2222222222222222222222222222222222222222";
const uid = `0x${"ab".repeat(32)}`;
const cast = (signature, ...args) => execFileSync("cast", ["calldata", signature, ...args], { encoding: "utf8" }).trim();
async function fixture() {
  const scope = { chainId: "eip155:91342", token, pool: "0x3333333333333333333333333333333333333333", factory: "0x4444444444444444444444444444444444444444", quoteToken: "0x4200000000000000000000000000000000000006", venue: "uniswap_v2", dataVersion: 1 };
  const policy = { version: "test-v1" }; const config = { stepSec: 60 };
  const c = { formatVersion: 1, subjectChainId: "91342", token, scopeHash: await kkoriHash("scope", scope), windowStart: 1000, windowEnd: 1120, evaluationStepSec: 60, observedBlockNumber: "12", observedBlockHash: uid, observationFinality: "finalized", policyVersion: "test-v1", policyHash: await kkoriHash("policy", policy), configHash: await kkoriHash("config", config), engineVersion: "test-v1", expectedCount: 2, passCount: 1, warnCount: 1, denyCount: 0, unknownCount: 0, currentRisk: "warn", currentRiskAt: 1120, evidenceHash: ZERO_HASH, evidenceURI: "https://evidence.invalid/report", sequence: "1" };
  const evidence = { formatVersion: 1, scope, policy, config, summary: certificateSummary(c), slots: [{ atSec: 1060, status: "pass" }, { atSec: 1120, status: "warn" }], artifacts: [] };
  c.evidenceHash = await kkoriHash("evidence", evidence);
  return { certificate: c, evidence, attester: issuer, expirationTimeSec: 2200, nowSec: 1200 };
}

test("register, attest and revoke calldata match independent Foundry ABI encoding", async () => {
  assert.equal(prepareRegistration(issuer).data, cast("register(string,address,bool)", KKORI_SCHEMA, ZERO_ADDRESS, "true"));
  const f = await fixture();
  const prepared = await prepareAttestation(f);
  const value = `(${schemaUid()},(${token},2200,true,${ZERO_HASH},${encodeCertificate(f.certificate)},0))`;
  assert.equal(prepared.data, cast("attest((bytes32,(address,uint64,bool,bytes32,bytes,uint256)))", value));
  assert.equal(prepareRevocation(uid, issuer).data, cast("revoke((bytes32,(bytes32,uint256)))", `(${schemaUid()},(${uid},0))`));
});

test("issuer rejects modified evidence and outage-as-risk counts before creating a transaction", async () => {
  const f = await fixture();
  f.evidence.slots[0].status = "unknown";
  await assert.rejects(prepareAttestation(f), /Evidence hash mismatch/);
  const deny = await fixture(); deny.certificate.denyCount = 1;
  await assert.rejects(prepareAttestation(deny), /Invalid v1 counts/);
});

test("ambiguous broadcast persists unknown state and never retries the signer", async () => {
  const states = []; let sends = 0;
  await assert.rejects(submitPrepared(prepareRegistration(issuer), {
    rpc: async () => "0x164ce", signer: { getAddress: async () => issuer, sendTransaction: async () => { sends++; throw new Error("endpoint contains secret"); } },
    onState: async state => { states.push(state.status); },
  }), /Submission outcome unknown/);
  assert.equal(sends, 1);
  assert.deepEqual(states, ["submitting", "submission_unknown"]);
});

test("receipt finality is separate from success and a changed block becomes reorg", async () => {
  const receipt = { transactionHash: uid, blockHash: uid, blockNumber: "0x10", status: "0x1" };
  const rpc = async (method, params) => method === "eth_chainId" ? "0x164ce" : method === "eth_getTransactionReceipt" ? receipt
    : params[0] === "finalized" || params[0] === "0xf" ? { number: "0xf", hash: uid } : { number: "0x10", hash: uid };
  assert.equal((await inspectReceipt(uid, { rpc })).status, "confirmed");
  assert.equal((await inspectReceipt(uid, { rpc: async (method) => method === "eth_chainId" ? "0x164ce" : method === "eth_getTransactionReceipt" ? receipt : { number: "0x10", hash: ZERO_HASH } })).status, "reorg");
});


test("artifact bytes are hashed by the issuer and caller mutation cannot skip retrieval", async () => {
  const content = new TextEncoder().encode("immutable raw observation");
  const f = await fixture();
  f.evidence.artifacts = [{ hash: `0x${createHash("sha256").update(content).digest("hex")}`, uri: "https://evidence.invalid/raw", bytes: content.length }];
  f.certificate.evidenceHash = await kkoriHash("evidence", f.evidence);
  await assert.rejects(prepareAttestation({ ...f, fetchArtifact: async () => true }), /length mismatched/);
  await assert.rejects(prepareAttestation({ ...f, fetchArtifact: async () => new Uint8Array(content.length) }), /Artifact hash mismatch/);
  await assert.rejects(prepareAttestation({ ...f, fetchArtifact: async () => content.slice(1) }), /length mismatched/);
  await assert.rejects(prepareAttestation({ ...f, fetchArtifact: async () => { throw Error("private RPC credential"); } }),
    error => error.message === "Artifact retrieval failed");
  let fetched = 0;
  const expectedArtifactHash = f.evidence.artifacts[0].hash;
  const pending = prepareAttestation({ ...f, fetchArtifact: async artifact => { fetched++; assert.equal(artifact.hash, expectedArtifactHash); return content; } });
  // The inputs were already copied synchronously, including the original artifact inventory.
  f.evidence.artifacts = [];
  assert.equal((await pending).operation, "attest");
  assert.equal(fetched, 1);
  const good = await fixture();
  good.evidence.artifacts = [{ hash: `0x${createHash("sha256").update(content).digest("hex")}`, uri: "https://evidence.invalid/raw", bytes: content.length }];
  good.certificate.evidenceHash = await kkoriHash("evidence", good.evidence);
  assert.equal((await prepareAttestation({ ...good, fetchArtifact: async () => content })).operation, "attest");
});

test("submission signs its checked snapshot despite asynchronous caller mutation", async () => {
  const prepared = { ...prepareRegistration(issuer) }, original = structuredClone(prepared);
  let sent;
  const hash = await submitPrepared(prepared, {
    rpc: async () => { prepared.to = issuer; prepared.data = "0xdeadbeef"; prepared.from = token; return "0x164ce"; },
    signer: { getAddress: async () => issuer, sendTransaction: async tx => { sent = tx; return uid; } },
    onState: async () => {},
  });
  assert.equal(hash, uid); assert.equal(sent.to, original.to); assert.equal(sent.data, original.data); assert.equal(sent.from, issuer);
  let sends = 0;
  await assert.rejects(submitPrepared({ ...original, data: `${original.data}00` }, {
    rpc: async () => "0x164ce", signer: { getAddress: async () => issuer, sendTransaction: async () => { sends++; return uid; } }, onState: async () => {},
  }));
  assert.equal(sends, 0);
});

test("expired prepared attestations are never sent, including expiry during durable persistence", async () => {
  const prepared = await prepareAttestation(await fixture());
  let sends = 0, time = 2_199_000;
  await assert.rejects(submitPrepared(prepared, {
    rpc: async () => "0x164ce", signer: { getAddress: async () => issuer, sendTransaction: async () => { sends++; return uid; } },
    now: () => time, onState: async () => { time = 2_200_000; },
  }), /expired/);
  assert.equal(sends, 0);
});

test("known transaction hash survives submitted-state persistence failure", async () => {
  let sends = 0;
  await assert.rejects(submitPrepared(prepareRegistration(issuer), {
    rpc: async () => "0x164ce", signer: { getAddress: async () => issuer, sendTransaction: async () => { sends++; return uid; } },
    onState: async state => { if (state.status === "submitted") throw Error("private storage detail"); },
  }), error => error.code === "SUBMISSION_STATE_FAILED" && error.transactionHash === uid && !error.message.includes("private storage"));
  assert.equal(sends, 1);
});

test("receipt checks the chain and canonical finality anchor before claiming finalized", async () => {
  await assert.rejects(inspectReceipt(uid, { rpc: async () => "0x1" }), /Unexpected RPC chain/);
  const receipt = { transactionHash: uid, blockHash: uid, blockNumber: "0x10", status: "0x1" };
  const rpc = async (method, params) => method === "eth_chainId" ? "0x164ce" : method === "eth_getTransactionReceipt" ? receipt
    : params[0] === "finalized" ? { number: "0x20", hash: uid } : params[0] === "0x20" ? { number: "0x20", hash: `0x${"cd".repeat(32)}` }
    : { number: "0x10", hash: uid };
  assert.equal((await inspectReceipt(uid, { rpc })).status, "reorg");
});
