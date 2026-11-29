import assert from "node:assert/strict";

// A deterministic CAS test double. The optional database mode uses the real
// Rust store; this implementation never substitutes contract or RPC behavior.
export function memoryJobStore(initial = []) {
  const jobs = new Map(initial.map(job => [job.id, structuredClone(job)]));
  const transitions = [];
  return {
    transitions,
    async seed(job) { assert.equal(jobs.has(job.id), false); jobs.set(job.id, structuredClone(job)); },
    async getJob(id) { assert.ok(jobs.has(id)); return structuredClone(jobs.get(id)); },
    async listJobs({ statuses, limit, cursor }) {
      const selected = [...jobs.values()].filter(job => statuses.includes(job.status) && (!cursor || job.id > cursor))
        .sort((a, b) => a.id.localeCompare(b.id));
      const page = selected.slice(0, limit);
      return { jobs: structuredClone(page), nextCursor: selected.length > limit ? page.at(-1).id : null };
    },
    async compareAndSwap(change) {
      const job = jobs.get(change.jobId); assert.ok(job); assert.equal(job.status, change.expected, "atomic CAS");
      if (change.nonce != null || change.revokeNonce != null) {
        const nonce = change.nonce ?? change.revokeNonce;
        for (const row of jobs.values()) {
          assert.ok(row.issuer_address !== change.issuerAddress || ![row.nonce, row.revoke_nonce].includes(nonce), "unique issuer nonce");
        }
      }
      if (change.issuerAddress != null) job.issuer_address = change.issuerAddress;
      if (change.nonce != null) job.nonce = change.nonce;
      if (change.revokeNonce != null) job.revoke_nonce = change.revokeNonce;
      if (change.preparedTransaction) job.prepared_tx_json = structuredClone(change.preparedTransaction);
      if (change.revokePreparedTransaction) job.revoke_prepared_tx_json = structuredClone(change.revokePreparedTransaction);
      const revoked = change.expected.startsWith("revocation_") || change.next.startsWith("revocation_") || change.next === "revoked"
        || change.expected === "quarantined" && job.revoke_nonce != null;
      if (change.txHash) job[revoked ? "revoke_tx_hash" : "tx_hash"] = change.txHash;
      if (change.receipt) job[revoked ? "revoke_receipt_json" : "receipt_json"] = structuredClone(change.receipt);
      if (change.uid) job.uid = change.uid;
      job.status = change.next; transitions.push(structuredClone(change));
    },
  };
}
