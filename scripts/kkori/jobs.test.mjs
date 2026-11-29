import test from "node:test";
import assert from "node:assert/strict";
import { readFile, mkdtemp, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { issueJob, reconcileSubmission, createCliJobStore } from "./jobs.mjs";
import { canonicalJson, decodeAbi } from "../../packages/core/dist/adapters/kkori/codec.js";

const vector = JSON.parse(await readFile(new URL("../../contracts/kkori-v1/backend-vector.json", import.meta.url), "utf8"));
const issuer = "0x9885ef191179d53fe51ea73fa741be72cbe71704";
const hash = `0x${"ab".repeat(32)}`;
const jobId = vector.certificate.evidenceHash;

function fixture() {
  const state = { job: { id: jobId, status: "prepared", chain_id: 91342,
    certificate_json: structuredClone(vector.certificate), evidence_hash: jobId,
    scope_hash: vector.certificate.scopeHash, sequence: 1, nonce: null, tx_hash: null },
  transitions: [], sends: [], reads: [] };
  const store = {
    getJob: async id => { assert.equal(id, jobId); return structuredClone(state.job); },
    compareAndSwap: async transition => {
      assert.equal(transition.jobId, jobId);
      if (state.job.status !== transition.expected) throw new Error("CAS conflict");
      state.transitions.push(structuredClone(transition));
      state.job.status = transition.next;
      if (transition.nonce) state.job.nonce = transition.nonce;
      if (transition.issuerAddress) state.job.issuer_address = transition.issuerAddress;
      if (transition.preparedTransaction) state.job.prepared_tx_json = structuredClone(transition.preparedTransaction);
      if (transition.txHash) state.job.tx_hash = transition.txHash;
    },
  };
  const options = { store, backendBaseUrl: "https://kkori.example.test", attester: issuer,
    expirationTimeSec: 3720, now: () => 120_000,
    rpc: async (method, params) => {
      if (method === "eth_chainId") return "0x164ce";
      assert.equal(method, "eth_getTransactionCount"); assert.deepEqual(params, [issuer, "pending"]);
      return "0x2a";
    },
    fetch: async (uri, options) => {
      assert.equal(options.redirect, "error"); assert.ok(options.signal instanceof AbortSignal);
      state.reads.push(uri);
      const body = uri.includes("/evidence/") ? canonicalJson(vector.manifest) : vector.rawArtifact.bodyUtf8;
      return new Response(body);
    },
    signer: { getAddress: async () => issuer, sendTransaction: async tx => {
      assert.equal(state.job.status, "submitting");
      assert.equal(state.job.nonce, "42"); assert.equal(state.job.issuer_address, issuer);
      assert.equal(state.job.prepared_tx_json.data, tx.data); assert.equal(tx.nonce, 42n);
      state.sends.push(tx); return hash;
    } },
  };
  return { state, options };
}

test("backend job and raw artifacts become a nonce-reserved durable submission", async () => {
  const { state, options } = fixture();
  options.refUid = `0x${"cd".repeat(32)}`;
  assert.deepEqual(await issueJob(jobId, options), { jobId, status: "submitted", transactionHash: hash, nonce: "42" });
  assert.deepEqual(state.transitions.map(t => `${t.expected}->${t.next}`), ["prepared->submitting", "submitting->submitted"]);
  assert.equal(state.job.tx_hash, hash); assert.equal(state.sends.length, 1);
  assert.equal(state.reads.length, 2);
  const [, , , refUid] = decodeAbi(["address", "uint64", "bool", "bytes32", "bytes", "uint256"],
    `0x${state.sends[0].data.slice(10 + 192)}`);
  assert.equal(refUid, options.refUid); // Linking renewal does not issue a revoke transaction.
  await assert.rejects(issueJob(jobId, options), /not eligible/);
  assert.equal(state.sends.length, 1);
});

test("concurrent callers compete through CAS and only one may invoke the signer", async () => {
  const { state, options } = fixture();
  const attempts = await Promise.allSettled([issueJob(jobId, options), issueJob(jobId, options)]);
  assert.equal(attempts.filter(a => a.status === "fulfilled").length, 1);
  assert.equal(attempts.filter(a => a.status === "rejected").length, 1);
  assert.equal(state.sends.length, 1);
  const rejected = fixture();
  rejected.options.store.compareAndSwap = async () => { throw Error("issuer nonce already reserved"); };
  await assert.rejects(issueJob(jobId, rejected.options), /already reserved/);
  assert.equal(rejected.state.sends.length, 0);
});

test("unknown submission is never retried and explicit reconciliation checks the durable calldata", async () => {
  const { state, options } = fixture();
  const send = options.signer.sendTransaction;
  options.signer.sendTransaction = async tx => { await send(tx); throw Error("private endpoint secret"); };
  await assert.rejects(issueJob(jobId, options), /Submission outcome unknown/);
  assert.equal(state.job.status, "submission_unknown");
  await assert.rejects(issueJob(jobId, options), /not eligible/);
  const prepared = state.job.prepared_tx_json;
  const tx = { hash, chainId: "0x164ce", nonce: "0x2a", from: issuer, to: prepared.to, input: prepared.data, value: "0x0" };
  const rpc = async method => method === "eth_chainId" ? "0x164ce" : tx;
  tx.input = "0xdeadbeef";
  await assert.rejects(reconcileSubmission(jobId, { store: options.store, rpc, transactionHash: hash }), /does not match/);
  assert.equal(state.job.status, "submission_unknown");
  tx.input = prepared.data;
  assert.deepEqual(await reconcileSubmission(jobId, { store: options.store, rpc, transactionHash: hash }),
    { jobId, status: "submitted", transactionHash: hash, nonce: "42" });
  assert.equal(state.sends.length, 1);
});

test("quarantine during ambiguous issuance attaches a verified known hash without clearing quarantine", async () => {
  const { state, options } = fixture();
  const send = options.signer.sendTransaction;
  options.signer.sendTransaction = async tx => { await send(tx); throw Error("lost send response"); };
  await assert.rejects(issueJob(jobId, options), /Submission outcome unknown/);
  state.job.status = "quarantined";
  const prepared = state.job.prepared_tx_json;
  const tx = { hash, chainId: "0x164ce", nonce: "0x2a", from: issuer, to: prepared.to, input: prepared.data, value: "0x0" };
  const rpc = async method => method === "eth_chainId" ? "0x164ce" : tx;
  tx.nonce = "0x2b";
  await assert.rejects(reconcileSubmission(jobId, { store: options.store, rpc, transactionHash: hash }), /does not match/);
  assert.equal(state.job.tx_hash, null);
  tx.nonce = "0x2a";
  assert.equal((await reconcileSubmission(jobId, { store: options.store, rpc, transactionHash: hash })).status, "quarantined");
  assert.equal(state.job.status, "quarantined"); assert.equal(state.job.tx_hash, hash);
  assert.deepEqual(state.transitions.at(-1), { jobId, expected: "quarantined", next: "quarantined", txHash: hash });
  await assert.rejects(issueJob(jobId, options), /not eligible/);
  await assert.rejects(reconcileSubmission(jobId, { store: options.store, rpc, transactionHash: hash }), /no reconcilable/);
  assert.equal(state.sends.length, 1);
});

test("untrusted API redirects, bytes and noncanonical manifests cannot reach reservation", async () => {
  for (const mode of ["artifact", "newline", "bom", "redirect", "length", "origin"]) {
    const { state, options } = fixture();
    const fetch = options.fetch;
    if (mode === "origin") state.job.certificate_json.evidenceURI = "https://attacker.invalid/private";
    options.fetch = async (uri, init) => {
      if (mode === "artifact" && uri.includes("/artifacts/")) return new Response("x".repeat(vector.rawArtifact.bytes));
      if (mode === "newline" && uri.includes("/evidence/")) return new Response(`${canonicalJson(vector.manifest)}\n`);
      if (mode === "bom" && uri.includes("/evidence/")) return new Response(`\ufeff${canonicalJson(vector.manifest)}`);
      if (mode === "redirect") return new Response(null, { status: 302, headers: { location: "https://attacker.invalid" } });
      if (mode === "length") return new Response("{}", { headers: { "content-length": "999999999" } });
      return fetch(uri, init);
    };
    await assert.rejects(issueJob(jobId, options));
    assert.equal(state.transitions.length, 0, mode); assert.equal(state.sends.length, 0, mode);
  }
});

test("expiration during persistence and wrong chain/account prevent signing", async () => {
  const { state, options } = fixture();
  let time = 120_000;
  options.now = () => time;
  const cas = options.store.compareAndSwap;
  options.store.compareAndSwap = async t => { await cas(t); time = 3_720_000; };
  await assert.rejects(issueJob(jobId, options), /expired/);
  assert.equal(state.job.status, "submitting"); assert.equal(state.sends.length, 0);
  for (const condition of ["chain", "account", "rpc_error"]) {
    const f = fixture();
    if (condition === "chain") f.options.rpc = async () => "0x1";
    if (condition === "account") f.options.signer.getAddress = async () => "0x1111111111111111111111111111111111111111";
    if (condition === "rpc_error") f.options.rpc = async () => { throw Error("private URL credential"); };
    await assert.rejects(issueJob(jobId, f.options), error => !error.message.includes("credential"));
    assert.equal(f.state.transitions.length, 0); assert.equal(f.state.sends.length, 0);
  }
});

test("post-broadcast persistence failure preserves hash and leaves a reconcilable reservation", async () => {
  const { state, options } = fixture();
  const cas = options.store.compareAndSwap;
  options.store.compareAndSwap = async t => {
    if (t.next === "submitted") throw Error("storage failure");
    return cas(t);
  };
  await assert.rejects(issueJob(jobId, options), error => error.code === "SUBMISSION_STATE_FAILED" && error.transactionHash === hash);
  assert.equal(state.job.status, "submitting"); assert.equal(state.sends.length, 1);
  assert.equal(state.job.prepared_tx_json.data, state.sends[0].data);
});

test("CLI adapter uses protected transition files, cleans them up and sanitizes command failures", async () => {
  const dir = await mkdtemp(join(tmpdir(), "kkori-cli-test-"));
  try {
    const script = join(dir, "cli.mjs"), trace = join(dir, "trace.json");
    await writeFile(script, `import {readFileSync,statSync,writeFileSync} from 'node:fs';
const [cmd,arg]=process.argv.slice(2);
if(process.env.FAIL){console.error('database secret');process.exit(1)}
if(cmd==='job'){console.log(JSON.stringify({id:arg,status:'prepared'}))}
else if(cmd==='transition'){const input=JSON.parse(readFileSync(arg,'utf8'));writeFileSync(process.env.TRACE,JSON.stringify({path:arg,mode:statSync(arg).mode&0o777,input}));console.log(JSON.stringify({status:input.next}))}
else if(cmd==='jobs'){const input=JSON.parse(readFileSync(arg,'utf8'));writeFileSync(process.env.TRACE,JSON.stringify({path:arg,mode:statSync(arg).mode&0o777,input}));console.log(JSON.stringify({jobs:[],nextCursor:null}))}
else process.exit(2);`);
    const store = createCliJobStore({ executable: process.execPath, args: [script], env: { ...process.env, TRACE: trace } });
    assert.deepEqual(await store.getJob(jobId), { id: jobId, status: "prepared" });
    const transition = { jobId, expected: "prepared", next: "submitting", nonce: "42", issuerAddress: issuer };
    await store.compareAndSwap(transition);
    const recorded = JSON.parse(await readFile(trace, "utf8"));
    assert.equal(recorded.mode, 0o600); assert.deepEqual(recorded.input, transition);
    await assert.rejects(readFile(recorded.path), { code: "ENOENT" });
    const query = { statuses: ["submitted"], limit: 25, cursor: "opaque-cursor" };
    assert.deepEqual(await store.listJobs(query), { jobs: [], nextCursor: null });
    const listed = JSON.parse(await readFile(trace, "utf8"));
    assert.equal(listed.mode, 0o600); assert.deepEqual(listed.input, query);
    await assert.rejects(readFile(listed.path), { code: "ENOENT" });
    await assert.rejects(store.listJobs({ ...query, limit: 101 }), /Invalid job list query/);
    const failed = createCliJobStore({ executable: process.execPath, args: [script], env: { ...process.env, FAIL: "1" } });
    await assert.rejects(failed.getJob(jobId), error => error.code === "JOB_STORE_FAILED" && !error.message.includes("secret"));
    const controller = new AbortController(); controller.abort();
    const cancelled = createCliJobStore({ executable: process.execPath, args: [script], signal: controller.signal });
    await assert.rejects(cancelled.getJob(jobId), error => error.code === "JOB_STORE_FAILED");
  } finally { await rm(dir, { recursive: true, force: true }); }
});
