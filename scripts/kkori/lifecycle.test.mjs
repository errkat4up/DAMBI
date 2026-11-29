import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { prepareAttestation } from "./issuer.mjs";
import { pollIssueJob, revokeJob, reconcileRevocation, pollRevocationJob } from "./lifecycle.mjs";
import { ATTESTED_TOPIC, ZERO_HASH, encodeAttestation, schemaUid } from "../../packages/core/dist/adapters/kkori/codec.js";
import { keccak256 } from "../../packages/core/dist/adapters/policy/onchain-policy.js";

const vector = JSON.parse(await readFile(new URL("../../contracts/kkori-v1/backend-vector.json", import.meta.url), "utf8"));
const issuer = "0x9885ef191179d53fe51ea73fa741be72cbe71704", EAS = "0x4200000000000000000000000000000000000021";
const h = n => `0x${BigInt(n).toString(16).padStart(64, "0")}`;
const hex = n => `0x${BigInt(n).toString(16)}`;
const uid = h(123), issueHash = h(124), revokeHash = h(125), jobId = vector.certificate.evidenceHash;
const addressTopic = a => `0x${"0".repeat(24)}${a.slice(2)}`;
const REVOKED_TOPIC = keccak256(new TextEncoder().encode("Revoked(address,address,bytes32,bytes32)"));

async function fixture() {
  const prepared = await prepareAttestation({ certificate: vector.certificate, evidence: vector.manifest,
    attester: issuer, nowSec: 130, expirationTimeSec: 1000,
    fetchArtifact: async () => new TextEncoder().encode(vector.rawArtifact.bodyUtf8) });
  const state = { job: { id: jobId, status: "submitted", chain_id: 91342, certificate_json: structuredClone(vector.certificate),
    evidence_hash: jobId, scope_hash: vector.certificate.scopeHash, sequence: 1, issuer_address: issuer,
    nonce: "7", tx_hash: issueHash, prepared_tx_json: structuredClone(prepared), uid: null, receipt_json: null },
  transitions: [], calls: [], sends: 0, latest: 20, stable: 5, revocation: false, missing: false };
  state.blocks = new Map([[3, 120], [5, 130], [10, 140], [20, 160], [30, 180], [40, 200]]
    .map(([number, timestamp]) => [number, { number: hex(number), timestamp: hex(timestamp), hash: h(number) }]));
  state.envelope = { uid, schemaUid: schemaUid(), timeSec: 140, expirationTimeSec: 1000, revocationTimeSec: 0,
    refUid: ZERO_HASH, recipient: vector.certificate.token, attester: issuer, revocable: true, data: structuredClone(vector.certificate) };
  const makeReceipt = (hash, number, signature) => ({ transactionHash: hash, blockHash: h(number), blockNumber: hex(number),
    transactionIndex: "0x0", from: issuer, to: EAS, status: "0x1", logs: [{ address: EAS,
      topics: [signature, addressTopic(vector.certificate.token), addressTopic(issuer), schemaUid()], data: uid,
      removed: false, transactionHash: hash, blockHash: h(number), blockNumber: hex(number), transactionIndex: "0x0", logIndex: "0x0" }] });
  state.issueReceipt = makeReceipt(issueHash, 10, ATTESTED_TOPIC);
  state.revokeReceipt = makeReceipt(revokeHash, 30, REVOKED_TOPIC);
  state.issueTx = { hash: issueHash, chainId: "0x164ce", nonce: "0x7", from: issuer, to: EAS,
    input: prepared.data, value: "0x0", blockHash: h(10), blockNumber: "0xa", transactionIndex: "0x0" };
  const store = {
    getJob: async id => { assert.equal(id, jobId); return structuredClone(state.job); },
    compareAndSwap: async transition => {
      assert.equal(transition.jobId, jobId);
      assert.equal(state.job.status, transition.expected, "durable CAS must not overwrite another worker");
      state.transitions.push(structuredClone(transition)); state.job.status = transition.next;
      if (transition.uid) state.job.uid = transition.uid;
      if (transition.receipt) state.job[transition.next.startsWith("revocation_") || transition.next === "revoked" ? "revoke_receipt_json" : "receipt_json"] = structuredClone(transition.receipt);
      if (transition.revokeNonce) state.job.revoke_nonce = transition.revokeNonce;
      if (transition.revokePreparedTransaction) state.job.revoke_prepared_tx_json = structuredClone(transition.revokePreparedTransaction);
      if (transition.txHash) state.job.revoke_tx_hash = transition.txHash;
    },
  };
  const rpc = async (method, params) => {
    state.calls.push([method, params]);
    switch (method) {
      case "eth_chainId": return "0x164ce";
      case "eth_getTransactionCount": assert.deepEqual(params, [issuer, "pending"]); return "0x8";
      case "eth_getTransactionReceipt": return state.missing ? null : params[0] === issueHash ? state.issueReceipt : state.revokeReceipt;
      case "eth_getTransactionByHash": return params[0] === issueHash ? state.issueTx : state.revokeTx;
      case "eth_getBlockByNumber": return state.blocks.get(params[0] === "latest" ? state.latest : ["finalized", "safe"].includes(params[0]) ? state.stable : Number(BigInt(params[0])));
      case "eth_call": {
        assert.equal(params[0].to, EAS); assert.equal(params[1].requireCanonical, true);
        const a = structuredClone(state.envelope);
        if (state.revocation && BigInt(params[1].blockHash) >= 30n) a.revocationTimeSec = 180;
        return encodeAttestation(a);
      }
      default: throw Error(`unexpected method ${method}`);
    }
  };
  const signer = { getAddress: async () => issuer, sendTransaction: async tx => {
    assert.equal(state.job.status, "revocation_submitting"); assert.equal(state.job.revoke_nonce, "8");
    assert.equal(tx.nonce, 8n); assert.equal(state.job.revoke_prepared_tx_json.data, tx.data); state.sends++;
    state.revokeTx = { hash: revokeHash, chainId: "0x164ce", nonce: "0x8", from: issuer, to: EAS,
      input: tx.data, value: "0x0", blockHash: h(30), blockNumber: "0x1e", transactionIndex: "0x0" };
    return revokeHash;
  } };
  return { state, store, rpc, signer };
}

test("issue polling binds EAS event/envelope and advances pending, confirmed, finalized", async () => {
  const f = await fixture(); f.state.missing = true;
  assert.equal((await pollIssueJob(jobId, f)).reason, "pending"); assert.equal(f.state.transitions.length, 0);
  f.state.missing = false; f.state.stable = 20;
  assert.equal((await pollIssueJob(jobId, { ...f, finality: "safe" })).status, "confirmed");
  assert.equal(f.state.job.uid, uid); assert.equal(f.state.job.receipt_json.transactionHash, issueHash);
  assert.equal((await pollIssueJob(jobId, f)).status, "finalized");
  assert.equal((await pollIssueJob(jobId, f)).status, "finalized");
  assert.deepEqual(f.state.transitions.map(t => t.next), ["confirmed", "finalized"]);
});

test("foreign transactions, log subjects and changed payloads cannot be recorded as issued", async () => {
  const mutations = [
    s => { s.issueTx.nonce = "0x8"; }, s => { s.issueTx.input = "0x1234"; }, s => { s.issueTx.to = issuer; },
    s => { s.issueTx.chainId = "0x1"; }, s => { s.issueReceipt.transactionHash = revokeHash; },
    s => { s.issueReceipt.logs[0].topics[1] = addressTopic(issuer); },
    s => { s.issueReceipt.logs[0].topics[3] = h(999); }, s => { s.issueReceipt.logs[0].data = h(999); },
    s => { s.issueReceipt.logs[0].removed = true; }, s => { s.issueReceipt.logs.push(s.issueReceipt.logs[0]); },
    s => { s.envelope.data.sequence = "2"; }, s => { s.envelope.expirationTimeSec++; },
    s => { s.envelope.refUid = h(999); }, s => { s.envelope.timeSec++; },
    s => { s.envelope.revocationTimeSec = 150; }, s => { s.job.prepared_tx_json.data += "00"; },
  ];
  for (const mutate of mutations) {
    const f = await fixture(); mutate(f.state);
    assert.equal((await pollIssueJob(jobId, f)).status, "quarantined");
    assert.deepEqual(f.state.transitions.map(t => t.next), ["quarantined"]);
  }
});

test("changed anchors and observation reorgs quarantine both pending and finalized jobs", async () => {
  const f = await fixture(); let reads = 0;
  const rpc = async (method, params) => {
    const result = await f.rpc(method, params);
    if (method === "eth_getBlockByNumber" && params[0] === "0x14" && ++reads === 1) return { ...result, hash: h(888) };
    return result;
  };
  assert.equal((await pollIssueJob(jobId, { ...f, rpc })).reason, "reorg");
  for (const status of ["submitted", "finalized"]) {
    const g = await fixture(); g.state.job.status = status;
    if (status === "finalized") { g.state.job.uid = uid; g.state.job.receipt_json = structuredClone(g.state.issueReceipt); }
    g.state.blocks.get(3).hash = h(555);
    assert.equal((await pollIssueJob(jobId, g)).reason, "observation_reorg");
    assert.equal(g.state.job.uid, uid);
    assert.equal(g.state.job.receipt_json.transactionHash, issueHash);
  }
  const disappeared = await fixture(); disappeared.state.job.status = "confirmed";
  disappeared.state.job.uid = uid; disappeared.state.job.receipt_json = structuredClone(disappeared.state.issueReceipt); disappeared.state.missing = true;
  assert.equal((await pollIssueJob(jobId, disappeared)).reason, "receipt_reorg");
});

test("quarantine before mining can later recover its UID and revoke without clearing quarantine", async () => {
  const f = await fixture(); f.state.blocks.get(3).hash = h(555); f.state.missing = true;
  assert.equal((await pollIssueJob(jobId, f)).status, "quarantined");
  assert.equal(f.state.job.uid, null);
  f.state.missing = false;
  assert.equal((await pollIssueJob(jobId, f)).status, "quarantined");
  assert.equal(f.state.job.uid, uid); assert.equal(f.state.job.receipt_json.transactionHash, issueHash);
  assert.equal((await revokeJob(jobId, f)).status, "revocation_submitted");
  assert.deepEqual(f.state.transitions.map(t => t.next), ["quarantined", "quarantined", "revocation_submitting", "revocation_submitted"]);
  const reverted = await fixture(); reverted.state.blocks.get(3).hash = h(555); reverted.state.missing = true;
  await pollIssueJob(jobId, reverted);
  reverted.state.missing = false; reverted.state.issueReceipt.status = "0x0"; reverted.state.stable = 20;
  assert.equal((await pollIssueJob(jobId, reverted)).status, "failed");
  assert.equal(reverted.state.job.uid, null); assert.equal(reverted.state.job.receipt_json.status, "0x0");
});

test("reverted transactions only become permanently failed after finalized", async () => {
  const f = await fixture(); f.state.issueReceipt.status = "0x0"; f.state.issueReceipt.logs = [];
  assert.equal((await pollIssueJob(jobId, f)).reason, "revert_unfinalized");
  f.state.stable = 20;
  assert.equal((await pollIssueJob(jobId, { ...f, finality: "safe" })).reason, "revert_unfinalized");
  assert.equal(f.state.transitions.length, 0);
  assert.equal((await pollIssueJob(jobId, f)).status, "failed");
  assert.equal(f.state.job.receipt_json.status, "0x0");
});

test("RPC outages and wrong-chain configuration leave durable state unchanged", async () => {
  for (const mode of ["outage", "chain"]) {
    const f = await fixture();
    await assert.rejects(pollIssueJob(jobId, { ...f, rpc: async method => {
      if (mode === "chain") return "0x1";
      if (method === "eth_chainId") return "0x164ce";
      throw Error("private URL credential");
    } }), error => !error.message.includes("credential"));
    assert.equal(f.state.transitions.length, 0);
  }
});

test("revocation reserves a separate nonce and records a proved finalized revoke", async () => {
  const f = await fixture(); await pollIssueJob(jobId, f);
  const issueReceipt = structuredClone(f.state.job.receipt_json);
  // A source reorg must not prevent withdrawal of an already issued certificate.
  f.state.job.status = "quarantined"; f.state.blocks.get(3).hash = h(444);
  assert.equal((await revokeJob(jobId, f)).status, "revocation_submitted");
  await assert.rejects(revokeJob(jobId, f), /not eligible/); assert.equal(f.state.sends, 1);
  f.state.revocation = true; f.state.latest = 40; f.state.stable = 20;
  assert.equal((await pollRevocationJob(jobId, f)).reason, "awaiting_finality");
  f.state.stable = 40;
  assert.equal((await pollRevocationJob(jobId, { ...f, finality: "safe" })).status, "revocation_submitted");
  assert.equal((await pollRevocationJob(jobId, f)).status, "revoked");
  assert.deepEqual(f.state.job.receipt_json, issueReceipt);
  assert.equal(f.state.job.revoke_receipt_json.transactionHash, revokeHash);
});

test("revocation ambiguity cannot retry and known hashes must match the reserved request", async () => {
  const f = await fixture(); await pollIssueJob(jobId, f);
  const send = f.signer.sendTransaction;
  f.signer.sendTransaction = async tx => { await send(tx); throw Error("private signer details"); };
  await assert.rejects(revokeJob(jobId, f), /Submission outcome unknown/);
  assert.equal(f.state.job.status, "revocation_unknown");
  await assert.rejects(revokeJob(jobId, f), /not eligible/);
  f.state.revokeTx.nonce = "0x9";
  await assert.rejects(reconcileRevocation(jobId, { ...f, transactionHash: revokeHash }), /transaction_binding_mismatch/);
  f.state.revokeTx.nonce = "0x8";
  assert.equal((await reconcileRevocation(jobId, { ...f, transactionHash: revokeHash })).status, "revocation_submitted");
  assert.equal(f.state.sends, 1);
});

test("in-flight revocation survives quarantine, reconciliation and finalized success or failure", async () => {
  for (const outcome of ["success", "reverted"]) {
    const f = await fixture(); await pollIssueJob(jobId, f);
    const send = f.signer.sendTransaction;
    f.signer.sendTransaction = async tx => { await send(tx); throw Error("lost send response"); };
    await assert.rejects(revokeJob(jobId, f), /Submission outcome unknown/);
    f.state.job.status = "quarantined";
    f.state.revokeTx.nonce = "0x9";
    await assert.rejects(reconcileRevocation(jobId, { ...f, transactionHash: revokeHash }), /transaction_binding_mismatch/);
    assert.equal(f.state.job.revoke_tx_hash, undefined);
    f.state.revokeTx.nonce = "0x8";
    assert.equal((await reconcileRevocation(jobId, { ...f, transactionHash: revokeHash })).status, "quarantined");
    assert.deepEqual(f.state.transitions.at(-1), { jobId, expected: "quarantined", next: "quarantined", txHash: revokeHash });
    f.state.latest = 40; f.state.stable = 20; f.state.revocation = true;
    if (outcome === "reverted") f.state.revokeReceipt.status = "0x0";
    assert.equal((await pollRevocationJob(jobId, f)).status, "quarantined");
    f.state.stable = 40;
    assert.equal((await pollRevocationJob(jobId, f)).status, outcome === "success" ? "revoked" : "revocation_failed");
    assert.equal(f.state.sends, 1);
    assert.equal(f.state.job.revoke_receipt_json.transactionHash, revokeHash);
  }
});

test("revocation failure waits for finalized and bad Revoked evidence is quarantined", async () => {
  const f = await fixture(); await pollIssueJob(jobId, f); await revokeJob(jobId, f);
  f.state.latest = 40; f.state.stable = 20; f.state.revokeReceipt.status = "0x0";
  assert.equal((await pollRevocationJob(jobId, f)).reason, "revert_unfinalized");
  f.state.stable = 40;
  assert.equal((await pollRevocationJob(jobId, f)).status, "revocation_failed");
  for (const mutate of [s => { s.revokeReceipt.logs[0].data = h(999); }, s => { s.revocation = false; }]) {
    const g = await fixture(); await pollIssueJob(jobId, g); await revokeJob(jobId, g);
    g.state.latest = 40; g.state.stable = 40; g.state.revocation = true; mutate(g.state);
    assert.equal((await pollRevocationJob(jobId, g)).status, "quarantined");
  }
});

test("nonce reservation failure never signs and post-broadcast DB failure retains its hash", async () => {
  for (const phase of ["before", "after"]) {
    const f = await fixture(); await pollIssueJob(jobId, f);
    const cas = f.store.compareAndSwap;
    f.store.compareAndSwap = async t => {
      if (t.next === (phase === "before" ? "revocation_submitting" : "revocation_submitted")) throw Error("store failure");
      return cas(t);
    };
    await assert.rejects(revokeJob(jobId, f), error => phase === "before" || error.code === "SUBMISSION_STATE_FAILED" && error.transactionHash === revokeHash);
    assert.equal(f.state.sends, phase === "before" ? 0 : 1);
    assert.equal(f.state.job.status, phase === "before" ? "confirmed" : "revocation_submitting");
  }
});
