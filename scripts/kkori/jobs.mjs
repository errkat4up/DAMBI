// Operator-side bridge. RPC, database credentials and signer remain host-owned.
import { execFile } from "node:child_process";
import { mkdtemp, writeFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, isAbsolute } from "node:path";
import { promisify } from "node:util";
import { prepareAttestation, submitPrepared } from "./issuer.mjs";
import { canonicalJson, isAddress, isHash, ZERO_HASH } from "../../packages/core/dist/adapters/kkori/codec.js";

const exec = promisify(execFile);
const requireValue = (condition, message) => { if (!condition) throw new Error(message); };
const quantity = value => typeof value === "string" && /^0x(?:0|[1-9a-f][0-9a-f]*)$/i.test(value);
const decimal = value => typeof value === "string" && /^(?:0|[1-9][0-9]*)$/.test(value);
const snapshot = value => JSON.parse(JSON.stringify(value));
const abort = signal => { if (signal?.aborted) throw new Error("Issuance cancelled"); };

/**
 * Store contract: getJob(id) returns the Rust `job ID` JSON (snake_case keys).
 * compareAndSwap(transition) resolves only after a durable, atomic transition;
 * conflicts MUST throw. The DB reserves (chain, issuer, nonce) across all jobs.
 */
export function createCliJobStore({ executable, args = [], env = process.env, timeoutMs = 30_000, signal }) {
  requireValue(typeof executable === "string" && isAbsolute(executable) && Array.isArray(args)
    && args.every(arg => typeof arg === "string") && Number.isSafeInteger(timeoutMs)
    && timeoutMs > 0 && timeoutMs <= 60_000, "Invalid job CLI configuration");
  const prefix = [...args], childEnv = { ...env };
  const run = async command => {
    try {
      const { stdout } = await exec(executable, [...prefix, ...command], {
        env: childEnv, encoding: "utf8", timeout: timeoutMs, maxBuffer: 16_777_216,
        windowsHide: true, signal,
      });
      return JSON.parse(stdout);
    } catch {
      const error = new Error("Job store command failed; inspect durable state before retry");
      error.code = "JOB_STORE_FAILED";
      throw error; // Do not surface subprocess stderr/environment credentials.
    }
  };
  const runWithInput = async (command, input) => {
    const body = JSON.stringify(input);
    const dir = await mkdtemp(join(tmpdir(), "kkori-operator-"));
    try {
      const path = join(dir, "input.json");
      await writeFile(path, body, { mode: 0o600, flag: "wx" });
      return await run([command, path]);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  };
  return Object.freeze({
    async getJob(id) {
      requireValue(isHash(id), "Invalid job ID");
      return run(["job", id]);
    },
    async compareAndSwap(transition) {
      const input = snapshot(transition);
      requireValue(isHash(input.jobId), "Invalid job ID");
      const result = await runWithInput("transition", input);
      requireValue(result?.status === input.next, "Unexpected job transition result");
    },
    async listJobs(query) {
      const input = snapshot(query);
      requireValue(Number.isSafeInteger(input?.limit) && input.limit >= 1 && input.limit <= 100
        && Array.isArray(input.statuses) && input.statuses.length >= 1 && input.statuses.length <= 16
        && input.statuses.every(status => typeof status === "string" && /^[a-z_]+$/.test(status))
        && (input.cursor == null || typeof input.cursor === "string" && input.cursor.length > 0 && input.cursor.length <= 2048),
      "Invalid job list query");
      const result = await runWithInput("jobs", input);
      requireValue(result && Array.isArray(result.jobs) && result.jobs.length <= input.limit,
        "Invalid job list result");
      return result;
    },
  });
}

function backendReader({ backendBaseUrl, fetch, timeoutMs, maxEvidenceBytes, signal }) {
  let base;
  try { base = new URL(backendBaseUrl); } catch { throw new Error("Invalid backend base URL"); }
  requireValue((base.protocol === "https:" || base.protocol === "http:" && ["127.0.0.1", "[::1]", "localhost"].includes(base.hostname))
    && !base.username && !base.password && !base.search && !base.hash, "Invalid backend base URL");
  requireValue(typeof fetch === "function" && Number.isSafeInteger(timeoutMs) && timeoutMs > 0 && timeoutMs <= 60_000
    && Number.isSafeInteger(maxEvidenceBytes) && maxEvidenceBytes > 0 && maxEvidenceBytes <= 16_777_216,
  "Invalid backend retrieval limits");
  const prefix = base.href.replace(/\/$/, "");
  const read = async (kind, hash, uri, limit) => {
    requireValue(isHash(hash) && uri === `${prefix}/v1/kkori/${kind}/${hash}`, "Evidence URI is outside the configured backend");
    abort(signal);
    let reader;
    try {
      const timeout = AbortSignal.timeout(timeoutMs);
      const response = await fetch(uri, { method: "GET", redirect: "error",
        signal: signal ? AbortSignal.any([signal, timeout]) : timeout });
      requireValue(response.status === 200 && !response.redirected && (!response.url || response.url === uri)
        && response.body, "Invalid backend response");
      const declared = response.headers.get("content-length");
      requireValue(declared === null || /^\d+$/.test(declared) && BigInt(declared) <= BigInt(limit), "Backend response limit exceeded");
      reader = response.body.getReader();
      const chunks = []; let length = 0;
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        length += value.byteLength;
        requireValue(length <= limit, "Backend response limit exceeded");
        chunks.push(value);
      }
      const bytes = new Uint8Array(length); let offset = 0;
      for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.byteLength; }
      return bytes;
    } catch {
      throw new Error("Backend evidence retrieval failed");
    } finally {
      if (reader) { await reader.cancel().catch(() => {}); reader.releaseLock(); }
    }
  };
  return {
    async evidence(certificate) {
      const raw = await read("evidence", certificate.evidenceHash, certificate.evidenceURI, maxEvidenceBytes);
      let body, value;
      try { body = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(raw); value = JSON.parse(body); }
      catch { throw new Error("Invalid evidence JSON"); }
      requireValue(canonicalJson(value) === body, "Evidence must be canonical JSON bytes");
      return value;
    },
    artifact: descriptor => read("artifacts", descriptor.hash, descriptor.uri, descriptor.bytes),
  };
}

async function checkChain(rpc) {
  const chain = await rpc("eth_chainId", []);
  requireValue(quantity(chain) && BigInt(chain) === 91342n, "Unexpected RPC chain");
}

const safeRpc = request => async (method, params) => {
  try { return await request(method, params); }
  catch { throw new Error("Issuer RPC request failed"); }
};

/**
 * One attempt only: job -> canonical evidence/raw bytes -> prepared tx -> nonce
 * reservation -> injected signer. No resubmission of submitting/unknown jobs.
 * The signer receives nonce as bigint and must use it exactly. Use a dedicated
 * issuer account: transactions sent outside this DB are not nonce-coordinated.
 */
export async function issueJob(jobId, { store, backendBaseUrl, attester, expirationTimeSec, rpc, signer, refUid = ZERO_HASH,
  fetch = globalThis.fetch, now = Date.now, signal, timeoutMs = 10_000, maxEvidenceBytes = 4_194_304,
  maxArtifactBytes = 16_777_216, maxArtifactTotalBytes = 67_108_864 }) {
  requireValue(isHash(jobId) && isAddress(attester) && typeof store?.getJob === "function"
    && typeof store?.compareAndSwap === "function" && typeof rpc === "function" && typeof now === "function"
    && typeof signer?.getAddress === "function" && typeof signer?.sendTransaction === "function", "Invalid issuance dependencies");
  const readAddress = signer.getAddress.bind(signer), send = signer.sendTransaction.bind(signer);
  const getAddress = async () => {
    try { return await readAddress(); } catch { throw new Error("Signer address lookup failed"); }
  };
  rpc = safeRpc(rpc);
  const getJob = store.getJob.bind(store), compareAndSwap = store.compareAndSwap.bind(store);
  const issuer = attester.toLowerCase();
  const reader = backendReader({ backendBaseUrl, fetch, timeoutMs, maxEvidenceBytes, signal });
  abort(signal);
  const job = snapshot(await getJob(jobId));
  requireValue(job?.id === jobId && job.status === "prepared" && job.chain_id === 91342
    && job.nonce == null && job.tx_hash == null, "Job is not eligible for a first submission; reconcile its existing state");
  const certificate = job.certificate_json;
  requireValue(certificate && job.evidence_hash === certificate.evidenceHash && job.id === certificate.evidenceHash
    && job.scope_hash === certificate.scopeHash && String(job.sequence) === certificate.sequence, "Job certificate mismatch");
  const evidence = await reader.evidence(certificate);
  const time = now();
  requireValue(Number.isSafeInteger(time) && time >= 0, "Invalid issuance clock");
  const prepared = await prepareAttestation({ certificate, evidence, attester: issuer, expirationTimeSec, refUid,
    nowSec: Math.floor(time / 1000), fetchArtifact: reader.artifact, maxArtifactBytes, maxArtifactTotalBytes });
  abort(signal);
  await checkChain(rpc);
  const account = await getAddress();
  requireValue(isAddress(account) && account.toLowerCase() === issuer, "Signer mismatch");
  const pendingNonce = await rpc("eth_getTransactionCount", [issuer, "pending"]);
  requireValue(quantity(pendingNonce) && BigInt(pendingNonce) < (1n << 64n) - 1n, "Invalid pending nonce");
  const nonce = BigInt(pendingNonce).toString();
  abort(signal);
  const transactionHash = await submitPrepared(prepared, { rpc, now,
    signer: { getAddress, sendTransaction: tx => { abort(signal); return send({ ...tx, nonce: BigInt(nonce) }); } },
    onState: async state => {
      if (state.status === "submitting") {
        abort(signal);
        await compareAndSwap({ jobId, expected: "prepared", next: "submitting", nonce,
          issuerAddress: issuer, preparedTransaction: state.prepared });
      } else {
        await compareAndSwap({ jobId, expected: "submitting", next: state.status,
          ...(state.transactionHash ? { txHash: state.transactionHash } : {}) });
      }
    },
  });
  return { jobId, status: "submitted", transactionHash, nonce };
}

/** Explicit reconciliation only: verify a known transaction against the durable
 * reservation, then update state. Does not sign, resend, or assert finality. */
export async function reconcileSubmission(jobId, { store, rpc, transactionHash }) {
  requireValue(isHash(jobId) && isHash(transactionHash) && transactionHash !== ZERO_HASH
    && typeof store?.getJob === "function" && typeof store?.compareAndSwap === "function"
    && typeof rpc === "function", "Invalid reconciliation dependencies");
  const compareAndSwap = store.compareAndSwap.bind(store);
  rpc = safeRpc(rpc);
  const job = snapshot(await store.getJob(jobId));
  const quarantined = job?.status === "quarantined" && job.tx_hash == null
    && job.revoke_nonce == null && job.revoke_tx_hash == null && job.revoke_prepared_tx_json == null;
  requireValue(job?.id === jobId && (quarantined || ["submitting", "submission_unknown"].includes(job.status))
    && job.chain_id === 91342 && decimal(job.nonce) && isAddress(job.issuer_address), "Job has no reconcilable reservation");
  const prepared = job.prepared_tx_json;
  requireValue(prepared?.operation === "attest" && prepared.chainId === 91342 && prepared.value === "0x0"
    && prepared.from === job.issuer_address && isAddress(prepared.to) && typeof prepared.data === "string",
  "Missing durable prepared transaction");
  await checkChain(rpc);
  const tx = snapshot(await rpc("eth_getTransactionByHash", [transactionHash]));
  requireValue(tx && tx.hash?.toLowerCase() === transactionHash.toLowerCase()
    && quantity(tx.chainId) && BigInt(tx.chainId) === 91342n
    && quantity(tx.nonce) && BigInt(tx.nonce).toString() === job.nonce
    && tx.from?.toLowerCase() === job.issuer_address && tx.to?.toLowerCase() === prepared.to
    && tx.input?.toLowerCase() === prepared.data && quantity(tx.value) && BigInt(tx.value) === 0n,
  "Known transaction does not match the reserved issuance");
  const status = quarantined ? "quarantined" : "submitted";
  await compareAndSwap({ jobId, expected: job.status, next: status, txHash: transactionHash.toLowerCase() });
  return { jobId, status, transactionHash: transactionHash.toLowerCase(), nonce: job.nonce };
}
