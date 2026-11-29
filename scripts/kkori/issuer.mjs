// Server tooling only. The installed browser SDK never owns an issuer key.
import { createHash } from "node:crypto";
import {
  KKORI_SCHEMA, ZERO_ADDRESS, ZERO_HASH, selector, word, encodeAbi, encodeCertificate,
  decodeCertificate, decodeAbi, canonicalJson, kkoriHash, certificateSummary, schemaUid, isAddress, isHash,
} from "../../packages/core/dist/adapters/kkori/codec.js";

const EAS = "0x4200000000000000000000000000000000000021";
const REGISTRY = "0x4200000000000000000000000000000000000020";
const requireValue = (condition, message) => { if (!condition) throw new Error(message); };
const unsigned = (operation, to, data, from) => Object.freeze({
  operation, chainId: 91342, to, data, value: "0x0", from,
});

export function prepareRegistration(attester) {
  requireValue(isAddress(attester), "Invalid attester");
  return unsigned("register", REGISTRY,
    selector("register(string,address,bool)") + encodeAbi(["string", "address", "bool"], [KKORI_SCHEMA, ZERO_ADDRESS, true]).slice(2), attester.toLowerCase());
}

/** Builds a transaction only after the immutable evidence has been prepared. */
export async function prepareAttestation({ certificate, evidence, attester, expirationTimeSec, nowSec, refUid = ZERO_HASH,
  fetchArtifact, maxArtifactBytes = 16_777_216, maxArtifactTotalBytes = 67_108_864 }) {
  requireValue(isAddress(attester) && isHash(refUid), "Invalid attestation identity");
  // Own all mutable inputs before the first hash/retrieval await. In particular,
  // caller mutation cannot remove artifact references after the manifest is hashed.
  const c = decodeCertificate(encodeCertificate(certificate));
  evidence = JSON.parse(canonicalJson(evidence));
  requireValue(Number.isSafeInteger(maxArtifactBytes) && maxArtifactBytes > 0
    && Number.isSafeInteger(maxArtifactTotalBytes) && maxArtifactTotalBytes >= maxArtifactBytes, "Invalid artifact limits");
  requireValue(c.subjectChainId === "91342" && isAddress(c.token) && c.sequence !== "0", "Invalid subject or sequence");
  requireValue(Number.isSafeInteger(nowSec * 1000) && nowSec >= c.windowEnd && Number.isSafeInteger(expirationTimeSec * 1000) && expirationTimeSec > nowSec, "Invalid expiration");
  requireValue(c.expectedCount > 0 && c.evaluationStepSec > 0 && c.windowEnd > c.windowStart && (c.windowEnd - c.windowStart) === c.expectedCount * c.evaluationStepSec, "Invalid evaluation grid");
  requireValue(c.denyCount === 0 && c.passCount + c.warnCount + c.unknownCount === c.expectedCount, "Invalid v1 counts");
  requireValue(c.currentRisk !== "deny" && c.currentRiskAt >= c.windowStart && c.currentRiskAt <= c.windowEnd, "Invalid current risk");
  requireValue(evidence?.formatVersion === 1 && canonicalJson(evidence.summary) === canonicalJson(certificateSummary(c)), "Evidence summary mismatch");
  requireValue(await kkoriHash("evidence", evidence) === c.evidenceHash, "Evidence hash mismatch");
  requireValue(await kkoriHash("scope", evidence.scope) === c.scopeHash && await kkoriHash("policy", evidence.policy) === c.policyHash && await kkoriHash("config", evidence.config) === c.configHash, "Evidence criteria mismatch");
  requireValue(evidence.scope.chainId === `eip155:${c.subjectChainId}` && evidence.scope.token.toLowerCase() === c.token.toLowerCase(), "Evidence subject mismatch");
  requireValue(Array.isArray(evidence.artifacts), "Missing artifact inventory");
  let artifactBytes = 0;
  requireValue(evidence.artifacts.length <= 1024, "Artifact inventory limit exceeded");
  if (evidence.artifacts.length) {
    requireValue(typeof fetchArtifact === "function", "Artifact retrieval required before issuance");
    for (const artifact of evidence.artifacts) {
      requireValue(artifact && isHash(artifact.hash) && typeof artifact.uri === "string"
        && Number.isSafeInteger(artifact.bytes) && artifact.bytes > 0 && artifact.bytes <= maxArtifactBytes,
      "Invalid artifact descriptor or size");
      artifactBytes += artifact.bytes;
      requireValue(Number.isSafeInteger(artifactBytes) && artifactBytes <= maxArtifactTotalBytes, "Artifact total size limit exceeded");
      // The injected loader owns an origin allowlist/timeout. It returns raw
      // bytes; a boolean claim cannot replace the length/SHA-256 comparison here.
      let bytes;
      try { bytes = await fetchArtifact(Object.freeze({ ...artifact })); }
      catch { throw new Error("Artifact retrieval failed"); }
      requireValue(bytes instanceof Uint8Array && bytes.byteLength === artifact.bytes,
        "Artifact unavailable or length mismatched");
      requireValue(`0x${createHash("sha256").update(bytes).digest("hex")}` === artifact.hash.toLowerCase(), "Artifact hash mismatch");
    }
  }
  const slots = evidence.slots;
  requireValue(Array.isArray(slots) && slots.length === c.expectedCount, "Missing evaluation slots");
  const counts = { pass: 0, warn: 0, unknown: 0 };
  slots.forEach((slot, i) => {
    requireValue(slot.atSec === c.windowStart + (i + 1) * c.evaluationStepSec && Object.hasOwn(counts, slot.status), "Invalid evaluation slot");
    counts[slot.status]++;
  });
  requireValue(counts.pass === c.passCount && counts.warn === c.warnCount && counts.unknown === c.unknownCount, "Evidence count mismatch");
  const payload = encodeCertificate(c);
  const inner = encodeAbi(["address", "uint64", "bool", "bytes32", "bytes", "uint256"], [c.token, expirationTimeSec, true, refUid, payload, 0]);
  const data = selector("attest((bytes32,(address,uint64,bool,bytes32,bytes,uint256)))")
    + word(32) + schemaUid().slice(2) + word(64) + inner.slice(2);
  return unsigned("attest", EAS, data, attester.toLowerCase());
}

export function prepareRevocation(uid, attester) {
  requireValue(isHash(uid) && uid !== ZERO_HASH && isAddress(attester), "Invalid revocation identity");
  return unsigned("revoke", EAS,
    selector("revoke((bytes32,(bytes32,uint256)))") + encodeAbi(["bytes32", "bytes32", "uint256"], [schemaUid(), uid, 0]).slice(2), attester.toLowerCase());
}

/** Decode the exact allowed ABI and own an immutable signing input snapshot. */
export function validatePreparedTransaction(prepared) {
  // Snapshot validation and signing input together, before invoking host code.
  const tx = Object.freeze({ operation: prepared?.operation, chainId: prepared?.chainId,
    to: prepared?.to, data: prepared?.data, value: prepared?.value, from: prepared?.from });
  requireValue(tx.chainId === 91342 && [EAS, REGISTRY].includes(tx.to), "Invalid prepared transaction");
  const operations = {
    register: [REGISTRY, selector("register(string,address,bool)")],
    attest: [EAS, selector("attest((bytes32,(address,uint64,bool,bytes32,bytes,uint256)))")],
    revoke: [EAS, selector("revoke((bytes32,(bytes32,uint256)))")],
  };
  const operation = operations[tx.operation];
  requireValue(operation && operation[0] === tx.to && typeof tx.data === "string" && tx.data.startsWith(operation[1])
    && /^0x(?:[0-9a-f]{2})+$/i.test(tx.data) && tx.value === "0x0" && isAddress(tx.from), "Invalid prepared operation");
  const args = `0x${tx.data.slice(10)}`;
  let expiry;
  if (tx.operation === "register") {
    const [schema, resolver, revocable] = decodeAbi(["string", "address", "bool"], args);
    requireValue(schema === KKORI_SCHEMA && resolver === ZERO_ADDRESS && revocable === true, "Invalid prepared registration");
  } else if (tx.operation === "revoke") {
    const [schema, uid, value] = decodeAbi(["bytes32", "bytes32", "uint256"], args);
    requireValue(schema === schemaUid() && uid !== ZERO_HASH && value === 0n, "Invalid prepared revocation");
  } else {
    // attest contains one dynamic outer tuple whose nested request starts at 64.
    const header = word(32) + schemaUid().slice(2) + word(64);
    requireValue(args.slice(2, 2 + header.length).toLowerCase() === header, "Invalid prepared attestation");
    const [recipient, expires, revocable, _ref, data, value] = decodeAbi(
      ["address", "uint64", "bool", "bytes32", "bytes", "uint256"], `0x${args.slice(2 + header.length)}`);
    const certificate = decodeCertificate(data);
    requireValue(recipient === certificate.token && certificate.subjectChainId === "91342"
      && revocable === true && value === 0n && expires > 0n && expires * 1000n <= BigInt(Number.MAX_SAFE_INTEGER), "Invalid prepared attestation");
    expiry = Number(expires) * 1000;
  }
  return Object.freeze({ tx, expirationTimeMs: expiry });
}

/**
 * The host must persist every onState transition before this promise resolves.
 * A send error is ambiguous: never auto-retry a possibly broadcast transaction.
 */
export async function submitPrepared(prepared, { rpc, signer, onState, now = Date.now }) {
  const { tx, expirationTimeMs: expiry } = validatePreparedTransaction(prepared);
  requireValue(typeof rpc === "function" && typeof signer?.getAddress === "function"
    && typeof signer?.sendTransaction === "function" && typeof onState === "function" && typeof now === "function", "Invalid submission dependencies");
  const getAddress = signer.getAddress.bind(signer), send = signer.sendTransaction.bind(signer);
  const chain = await rpc("eth_chainId", []);
  requireValue(typeof chain === "string" && /^0x[0-9a-f]+$/i.test(chain) && BigInt(chain) === 91342n, "Unexpected RPC chain");
  const account = await getAddress();
  requireValue(isAddress(account) && account.toLowerCase() === tx.from.toLowerCase(), "Signer mismatch");
  const checkExpiry = () => {
    const time = now();
    requireValue(Number.isSafeInteger(time) && time >= 0, "Invalid submission clock");
    requireValue(expiry === undefined || time < expiry, "Prepared attestation expired; prepare a fresh review");
  };
  checkExpiry();
  await onState({ status: "submitting", prepared: tx });
  checkExpiry(); // Durable persistence or an operator review may have taken time.
  let hash;
  try {
    hash = await send({ chainId: tx.chainId, to: tx.to, from: tx.from, data: tx.data, value: 0n });
    requireValue(isHash(hash) && hash !== ZERO_HASH, "Invalid transaction hash");
  } catch {
    try { await onState({ status: "submission_unknown", prepared: tx }); }
    catch { /* Preserve the ambiguous broadcast classification even if persistence failed. */ }
    throw new Error("Submission outcome unknown; reconcile signer nonce/transaction before retry");
  }
  try { await onState({ status: "submitted", transactionHash: hash, prepared: tx }); }
  catch {
    const error = new Error("Transaction was broadcast but submitted-state persistence failed; reconcile its hash before retry");
    error.code = "SUBMISSION_STATE_FAILED";
    error.transactionHash = hash;
    throw error;
  }
  return hash;
}

/** One nonblocking poll; caller schedules retries and owns durable job state. */
export async function inspectReceipt(transactionHash, { rpc, finality = "finalized" }) {
  requireValue(isHash(transactionHash) && transactionHash !== ZERO_HASH && ["safe", "finalized"].includes(finality), "Invalid receipt request");
  const chain = await rpc("eth_chainId", []);
  requireValue(typeof chain === "string" && /^0x[0-9a-f]+$/i.test(chain) && BigInt(chain) === 91342n, "Unexpected RPC chain");
  const response = await rpc("eth_getTransactionReceipt", [transactionHash]);
  if (response === null) return { status: "submitted", transactionHash };
  const receipt = structuredClone(response);
  const quantity = (value) => typeof value === "string" && /^0x(?:0|[1-9a-f][0-9a-f]*)$/i.test(value);
  const blockValid = (block) => block && isHash(block.hash) && block.hash !== ZERO_HASH && quantity(block.number);
  const sameBlock = (block, number, hash) => blockValid(block) && BigInt(block.number) === BigInt(number) && block.hash.toLowerCase() === hash.toLowerCase();
  requireValue(receipt.transactionHash?.toLowerCase() === transactionHash.toLowerCase() && isHash(receipt.blockHash)
    && quantity(receipt.blockNumber), "Invalid receipt");
  const block = await rpc("eth_getBlockByNumber", [receipt.blockNumber, false]);
  if (!sameBlock(block, receipt.blockNumber, receipt.blockHash)) return { status: "reorg", transactionHash };
  requireValue(receipt.status === "0x0" || receipt.status === "0x1", "Invalid receipt status");
  if (receipt.status === "0x0") return { status: "reverted", transactionHash, receipt };
  const anchor = structuredClone(await rpc("eth_getBlockByNumber", [finality, false]));
  requireValue(blockValid(anchor), "Missing finality anchor");
  const anchorAgain = await rpc("eth_getBlockByNumber", [anchor.number, false]);
  const again = await rpc("eth_getBlockByNumber", [receipt.blockNumber, false]);
  if (!sameBlock(anchorAgain, anchor.number, anchor.hash) || !sameBlock(again, receipt.blockNumber, receipt.blockHash)) {
    return { status: "reorg", transactionHash };
  }
  return { status: BigInt(anchor.number) >= BigInt(receipt.blockNumber) ? finality : "confirmed", transactionHash, receipt };
}
