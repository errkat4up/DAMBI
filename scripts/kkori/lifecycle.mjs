// Operator lifecycle tooling. RPC is a trusted host boundary, not a light client.
import { prepareRevocation, submitPrepared } from "./issuer.mjs";
import {
  ATTESTED_TOPIC, ZERO_HASH, canonicalJson, decodeAbi, decodeAttestation, decodeCertificate,
  encodeCertificate, isAddress, isDecimal, isHash, isHex, schemaUid, selector, word,
} from "../../packages/core/dist/adapters/kkori/codec.js";
import { keccak256 } from "../../packages/core/dist/adapters/policy/onchain-policy.js";

const EAS = "0x4200000000000000000000000000000000000021";
const REVOKED_TOPIC = keccak256(new TextEncoder().encode("Revoked(address,address,bytes32,bytes32)"));
const copy = value => structuredClone(value);
const equal = (a, b) => typeof a === "string" && typeof b === "string" && a.toLowerCase() === b.toLowerCase();
const quantity = value => typeof value === "string" && /^0x(?:0|[1-9a-f][0-9a-f]*)(?![\s\S])/i.test(value);
const hex = value => `0x${BigInt(value).toString(16)}`;
const topicAddress = value => `0x${"0".repeat(24)}${value.slice(2).toLowerCase()}`;
const at = block => ({ blockHash: block.hash, requireCanonical: true });
class IntegrityError extends Error { constructor(reason) { super(reason); this.reason = reason; } }
const ensure = (condition, reason) => { if (!condition) throw new IntegrityError(reason); };
function decode(fn, reason = "invalid_attestation") {
  try { return fn(); } catch (error) { if (error instanceof IntegrityError) throw error; throw new IntegrityError(reason); }
}
const abort = signal => { if (signal?.aborted) throw new Error("Lifecycle operation cancelled"); };

function dependencies(jobId, store, request) {
  if (!isHash(jobId) || typeof store?.getJob !== "function" || typeof store?.compareAndSwap !== "function"
    || typeof request !== "function") throw new Error("Invalid lifecycle dependencies");
  return {
    getJob: store.getJob.bind(store), cas: store.compareAndSwap.bind(store),
    rpc: async (method, params) => {
      try { return copy(await request(method, params)); }
      catch { throw new Error(`Lifecycle RPC failed: ${method}`); }
    },
  };
}
async function chain(rpc) {
  const value = await rpc("eth_chainId", []);
  // Wrong chain is a host configuration failure: never quarantine a valid job.
  if (!quantity(value) || BigInt(value) !== 91342n) throw new Error("Unexpected RPC chain");
}
async function block(rpc, tag) {
  const value = await rpc("eth_getBlockByNumber", [tag, false]);
  ensure(value && quantity(value.number) && quantity(value.timestamp) && isHash(value.hash) && value.hash !== ZERO_HASH,
    "canonical_block_missing");
  ensure(BigInt(value.timestamp) <= BigInt(Number.MAX_SAFE_INTEGER), "invalid_block_time");
  if (quantity(tag)) ensure(BigInt(value.number) === BigInt(tag), "block_number_mismatch");
  return { number: BigInt(value.number).toString(), hash: value.hash.toLowerCase(), timestampSec: Number(BigInt(value.timestamp)) };
}
async function recheck(rpc, blocks) {
  const unique = new Map();
  for (const value of blocks) {
    const known = unique.get(value.number);
    ensure(!known || known.hash === value.hash, "reorg");
    unique.set(value.number, value);
  }
  for (const value of unique.values()) {
    const again = await block(rpc, hex(value.number));
    ensure(again.hash === value.hash && again.timestampSec === value.timestampSec, "reorg");
  }
  await chain(rpc);
}

function issueRequest(job) {
  const tx = job.prepared_tx_json;
  ensure(job.chain_id === 91342 && isAddress(job.issuer_address) && isDecimal(job.nonce)
    && tx?.operation === "attest" && tx.chainId === 91342 && tx.to === EAS && tx.value === "0x0"
    && equal(tx.from, job.issuer_address) && isHex(tx.data), "invalid_issue_reservation");
  const header = selector("attest((bytes32,(address,uint64,bool,bytes32,bytes,uint256)))")
    + word(32) + schemaUid().slice(2) + word(64);
  ensure(tx.data.startsWith(header), "invalid_prepared_attestation");
  const [recipient, expires, revocable, refUid, payload, value] = decode(() => decodeAbi(
    ["address", "uint64", "bool", "bytes32", "bytes", "uint256"], `0x${tx.data.slice(header.length)}`));
  const certificate = decode(() => decodeCertificate(payload));
  ensure(revocable === true && value === 0n && expires > 0n && expires <= BigInt(Number.MAX_SAFE_INTEGER)
    && recipient === certificate.token && certificate.subjectChainId === "91342"
    && decode(() => encodeCertificate(job.certificate_json)) === payload
    && job.id === certificate.evidenceHash && job.evidence_hash === certificate.evidenceHash
    && job.scope_hash === certificate.scopeHash && String(job.sequence) === certificate.sequence,
  "prepared_certificate_mismatch");
  return { tx, certificate, payload, recipient, expires: Number(expires), refUid };
}
function revokeRequest(job) {
  ensure(isHash(job.uid) && job.uid !== ZERO_HASH && isDecimal(job.revoke_nonce), "invalid_revoke_reservation");
  const expected = prepareRevocation(job.uid, job.issuer_address);
  ensure(decode(() => canonicalJson(job.revoke_prepared_tx_json)) === canonicalJson(expected), "invalid_prepared_revocation");
  return expected;
}
function transactionMatches(tx, prepared, nonce, hash) {
  ensure(tx && equal(tx.hash, hash) && equal(tx.from, prepared.from) && equal(tx.to, prepared.to)
    && equal(tx.input, prepared.data) && quantity(tx.nonce) && BigInt(tx.nonce).toString() === nonce
    && quantity(tx.value) && BigInt(tx.value) === 0n && quantity(tx.chainId) && BigInt(tx.chainId) === 91342n,
  "transaction_binding_mismatch");
}
function receiptMatches(receipt, tx, hash, oldReceipt) {
  ensure(receipt && equal(receipt.transactionHash, hash) && isHash(receipt.blockHash)
    && quantity(receipt.blockNumber) && ["0x0", "0x1"].includes(receipt.status)
    && equal(receipt.from, tx.from) && equal(receipt.to, tx.to)
    && equal(tx.blockHash, receipt.blockHash) && quantity(tx.blockNumber)
    && BigInt(tx.blockNumber) === BigInt(receipt.blockNumber)
    && quantity(tx.transactionIndex) && quantity(receipt.transactionIndex)
    && BigInt(tx.transactionIndex) === BigInt(receipt.transactionIndex), "receipt_binding_mismatch");
  if (oldReceipt) ensure(equal(oldReceipt.transactionHash, receipt.transactionHash)
    && equal(oldReceipt.blockHash, receipt.blockHash) && oldReceipt.blockNumber === receipt.blockNumber
    && oldReceipt.status === receipt.status, "receipt_reorg");
}
function eventUid(receipt, request, issuer, revoked) {
  ensure(Array.isArray(receipt.logs) && receipt.logs.length <= 4096, "invalid_receipt_logs");
  const signature = revoked ? REVOKED_TOPIC : ATTESTED_TOPIC;
  const matches = receipt.logs.filter(log => equal(log?.address, EAS) && equal(log?.topics?.[0], signature));
  ensure(matches.length === 1, "attestation_event_mismatch");
  const log = matches[0];
  ensure(log.removed === false && Array.isArray(log.topics) && log.topics.length === 4
    && equal(log.topics[1], topicAddress(request.recipient)) && equal(log.topics[2], topicAddress(issuer))
    && equal(log.topics[3], schemaUid()) && isHash(log.data) && log.data !== ZERO_HASH
    && equal(log.transactionHash, receipt.transactionHash) && equal(log.blockHash, receipt.blockHash)
    && quantity(log.blockNumber) && BigInt(log.blockNumber) === BigInt(receipt.blockNumber)
    && quantity(log.transactionIndex) && BigInt(log.transactionIndex) === BigInt(receipt.transactionIndex)
    && quantity(log.logIndex), "attestation_event_mismatch");
  return log.data.toLowerCase();
}
async function attestation(rpc, uid, anchor) {
  const encoded = await rpc("eth_call", [{ to: EAS, data: `${selector("getAttestation(bytes32)")}${uid.slice(2)}` }, at(anchor)]);
  return decode(() => decodeAttestation(encoded));
}
function envelopeMatches(a, uid, request, issuer) {
  ensure(equal(a.uid, uid) && equal(a.schemaUid, schemaUid()) && equal(a.attester, issuer)
    && a.recipient === request.recipient && a.expirationTimeSec === request.expires
    && a.refUid === request.refUid && a.revocable === true
    && encodeCertificate(a.data) === request.payload && a.timeSec >= request.certificate.windowEnd
    && a.expirationTimeSec > a.timeSec, "attestation_binding_mismatch");
}
async function observation(rpc, request) {
  const c = request.certificate;
  const observed = await block(rpc, hex(c.observedBlockNumber));
  ensure(equal(observed.hash, c.observedBlockHash) && observed.timestampSec >= c.windowEnd, "observation_reorg");
  return observed;
}

async function poll(jobId, { store, rpc: request, finality = "finalized" }, revoked) {
  if (!["safe", "finalized"].includes(finality)) throw new Error("Invalid finality");
  const { getJob, cas, rpc } = dependencies(jobId, store, request);
  const job = copy(await getJob(jobId));
  const recoverUid = !revoked && job?.status === "quarantined" && !job.uid && isHash(job.tx_hash);
  const recoverRevoke = revoked && job?.status === "quarantined" && isHash(job.revoke_tx_hash)
    && isDecimal(job.revoke_nonce) && job.revoke_prepared_tx_json != null;
  if (job?.id !== jobId || !recoverUid && !recoverRevoke
    && !(revoked ? ["revocation_submitted", "revoked"] : ["submitted", "confirmed", "finalized"]).includes(job.status)) {
    throw new Error("Job is not eligible for lifecycle polling");
  }
  await chain(rpc);
  let uid = job.uid, receipt, anchor;
  try {
    const issue = issueRequest(job);
    const prepared = revoked ? revokeRequest(job) : issue.tx;
    const txHash = revoked ? job.revoke_tx_hash : job.tx_hash;
    ensure(isHash(txHash) && txHash !== ZERO_HASH, "missing_transaction_hash");
    // A changed source block invalidates the certificate, but must not prevent
    // discovery of its issued UID: that UID is needed to revoke the bad proof.
    let observed, observationFailure;
    if (!revoked) {
      try { observed = await observation(rpc, issue); }
      catch (error) {
        if (!(error instanceof IntegrityError)) throw error;
        observationFailure = error.reason;
      }
    }
    receipt = await rpc("eth_getTransactionReceipt", [txHash]);
    if (receipt === null) {
      ensure(!(revoked ? job.revoke_receipt_json : job.receipt_json), "receipt_reorg");
      if (observed) await recheck(rpc, [observed]);
      if (observationFailure && !recoverUid) throw new IntegrityError(observationFailure);
      return { jobId, status: job.status, transactionHash: txHash, reason: "pending" };
    }
    const tx = await rpc("eth_getTransactionByHash", [txHash]);
    transactionMatches(tx, prepared, revoked ? job.revoke_nonce : job.nonce, txHash);
    receiptMatches(receipt, tx, txHash, revoked ? job.revoke_receipt_json : job.receipt_json);
    const mined = await block(rpc, receipt.blockNumber);
    ensure(equal(mined.hash, receipt.blockHash), "receipt_reorg");
    const latest = await block(rpc, "latest");
    const stable = await block(rpc, finality);
    anchor = { ...stable, finality };
    ensure(BigInt(stable.number) <= BigInt(latest.number) && BigInt(mined.number) <= BigInt(latest.number)
      && (!observed || BigInt(observed.number) <= BigInt(mined.number)), "inconsistent_anchor");
    const references = [mined, latest, stable, ...(observed ? [observed] : [])];
    const finalized = finality === "finalized" && BigInt(mined.number) <= BigInt(stable.number);
    if (receipt.status === "0x0") {
      await recheck(rpc, references);
      if (!finalized) return { jobId, status: job.status, transactionHash: txHash, reason: "revert_unfinalized", anchor };
      ensure(job.status === (revoked ? "revocation_submitted" : "submitted")
        || recoverUid && job.revoke_nonce == null && job.revoke_tx_hash == null || recoverRevoke, "receipt_reorg");
      const next = revoked ? "revocation_failed" : "failed";
      await cas({ jobId, expected: job.status, next, receipt });
      return { jobId, status: next, transactionHash: txHash, reason: "transaction_reverted", anchor };
    }
    const emittedUid = eventUid(receipt, issue, job.issuer_address, revoked);
    ensure(!uid || equal(uid, emittedUid), "uid_mismatch");
    const a = await attestation(rpc, emittedUid, mined);
    envelopeMatches(a, emittedUid, issue, job.issuer_address);
    if (revoked) {
      ensure(a.revocationTimeSec === mined.timestampSec && a.revocationTimeSec >= a.timeSec, "revocation_not_proven");
    } else {
      ensure(a.timeSec === mined.timestampSec && a.revocationTimeSec === 0, "issuance_not_proven");
    }
    const current = mined.hash === latest.hash ? a : await attestation(rpc, emittedUid, latest);
    ensure(canonicalJson(current) === canonicalJson(a), revoked ? "revocation_changed" : "attestation_state_changed");
    await recheck(rpc, references);
    uid = emittedUid; // Preserve only a UID validated through both event and envelope.
    if (observationFailure || recoverUid) {
      await cas({ jobId, expected: job.status, next: "quarantined", uid, receipt });
      return { jobId, status: "quarantined", uid, transactionHash: txHash,
        reason: observationFailure ?? "quarantined_issuance_recovered", anchor };
    }
    if (revoked) {
      if (!finalized) return { jobId, status: job.status, uid, transactionHash: txHash, reason: "awaiting_finality", anchor };
      if (job.status !== "revoked") await cas({ jobId, expected: job.status, next: "revoked", uid, receipt });
      return { jobId, status: "revoked", uid, transactionHash: txHash, anchor };
    }
    let status = job.status;
    if (status === "submitted") {
      await cas({ jobId, expected: status, next: "confirmed", uid, receipt });
      status = "confirmed";
    }
    if (finalized && status === "confirmed") {
      await cas({ jobId, expected: status, next: "finalized", uid, receipt });
      status = "finalized";
    }
    return { jobId, status, uid, transactionHash: txHash, anchor };
  } catch (error) {
    if (!(error instanceof IntegrityError)) throw error;
    if (!recoverUid && !recoverRevoke) await cas({ jobId, expected: job.status, next: "quarantined", ...(uid ? { uid } : {}) });
    return { jobId, status: "quarantined", ...(uid ? { uid } : {}), reason: error.reason };
  }
}

/** One bounded read cycle; safe confirms, only finalized can finalize/fail. */
export const pollIssueJob = (jobId, options) => poll(jobId, options, false);

/** Revocation intentionally remains possible when the original observation was
 * reorganized. It binds the issued UID/payload, not the old observation's safety. */
export async function revokeJob(jobId, { store, rpc: request, signer, now = Date.now, signal }) {
  const { getJob, cas, rpc } = dependencies(jobId, store, request);
  if (typeof signer?.getAddress !== "function" || typeof signer?.sendTransaction !== "function") throw new Error("Invalid revocation signer");
  const readAddress = signer.getAddress.bind(signer), send = signer.sendTransaction.bind(signer);
  const getAddress = async () => {
    try { return await readAddress(); } catch { throw new Error("Signer address lookup failed"); }
  };
  abort(signal);
  const job = copy(await getJob(jobId));
  if (job?.id !== jobId || !["confirmed", "finalized", "quarantined"].includes(job.status)
    || job.revoke_nonce != null || job.revoke_tx_hash != null) throw new Error("Job is not eligible for a first revocation; reconcile its existing state");
  const issue = issueRequest(job);
  ensure(isHash(job.uid) && job.uid !== ZERO_HASH, "missing_issued_uid");
  await chain(rpc);
  const latest = await block(rpc, "latest");
  const a = await attestation(rpc, job.uid, latest);
  envelopeMatches(a, job.uid, issue, job.issuer_address);
  ensure(a.revocationTimeSec === 0 && a.timeSec <= latest.timestampSec,
    "attestation_not_revocable");
  await recheck(rpc, [latest]);
  const address = await getAddress();
  ensure(equal(address, job.issuer_address), "signer_mismatch");
  const pendingNonce = await rpc("eth_getTransactionCount", [job.issuer_address, "pending"]);
  ensure(quantity(pendingNonce) && BigInt(pendingNonce) < (1n << 64n) - 1n, "invalid_pending_nonce");
  const nonce = BigInt(pendingNonce).toString();
  const prepared = prepareRevocation(job.uid, job.issuer_address);
  const transactionHash = await submitPrepared(prepared, { rpc, now,
    signer: { getAddress, sendTransaction: tx => { abort(signal); return send({ ...tx, nonce: BigInt(nonce) }); } },
    onState: async state => {
      if (state.status === "submitting") {
        abort(signal);
        await cas({ jobId, expected: job.status, next: "revocation_submitting", issuerAddress: job.issuer_address,
          revokeNonce: nonce, revokePreparedTransaction: state.prepared });
      } else {
        await cas({ jobId, expected: "revocation_submitting",
          next: state.status === "submitted" ? "revocation_submitted" : "revocation_unknown",
          ...(state.transactionHash ? { txHash: state.transactionHash } : {}) });
      }
    },
  });
  return { jobId, status: "revocation_submitted", uid: job.uid, transactionHash, nonce };
}

/** Reconcile a known hash without signing or resending any transaction. */
export async function reconcileRevocation(jobId, { store, rpc: request, transactionHash }) {
  const { getJob, cas, rpc } = dependencies(jobId, store, request);
  if (!isHash(transactionHash) || transactionHash === ZERO_HASH) throw new Error("Invalid transaction hash");
  const job = copy(await getJob(jobId));
  const quarantined = job?.status === "quarantined" && job.revoke_tx_hash == null
    && isDecimal(job.revoke_nonce) && job.revoke_prepared_tx_json != null;
  if (job?.id !== jobId || !quarantined && !["revocation_submitting", "revocation_unknown"].includes(job.status)) {
    throw new Error("Job has no reconcilable revocation");
  }
  issueRequest(job);
  const prepared = revokeRequest(job);
  await chain(rpc);
  transactionMatches(await rpc("eth_getTransactionByHash", [transactionHash]), prepared, job.revoke_nonce, transactionHash);
  const status = quarantined ? "quarantined" : "revocation_submitted";
  await cas({ jobId, expected: job.status, next: status, txHash: transactionHash.toLowerCase() });
  return { jobId, status, uid: job.uid, transactionHash: transactionHash.toLowerCase(), nonce: job.revoke_nonce };
}

/** Finalizes a proved revoke only after finalized, including reverted outcomes. */
export const pollRevocationJob = (jobId, options) => poll(jobId, options, true);
