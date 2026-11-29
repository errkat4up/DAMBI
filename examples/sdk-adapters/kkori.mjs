import { createCore } from "@dambi/core";
import { decoderSnapshot } from "@dambi/core/decoders";
import { createKkoriClient } from "@dambi/core/adapters";

/** Host configuration supplies RPC access; never embed the service's Nodit key. */
export async function createKkoriWallet(coreConfig, clientOptions) {
  const client = createKkoriClient(clientOptions);
  try {
    const core = await createCore({
      ...coreConfig, decoderSnapshot,
      kkori: clientOptions.config,
      ports: { ...coreConfig.ports, kkori: client },
    });
    return { core, client };
  } catch (error) {
    client.dispose();
    throw error;
  }
}

const labels = { clear: "관측 범위에서 경고 미검출", warn: "주의", deny: "경고", unknown: "평가불가" };
const percent = (count, total) => `${(100 * count / total).toFixed(1)}%`;

/** Keep transaction policy, asset risk and proof status separate in the host UI. */
export function describeKkori(verdict, now = Date.now()) {
  return {
    transaction: { decision: verdict.decision, source: verdict.source, reasons: verdict.reasons },
    assets: (verdict.kkori?.targets ?? []).map(target => {
      const verified = Number.isSafeInteger(now) && now >= 0 && target.verification === "verified"
        && Number.isSafeInteger(target.validUntil) && now < target.validUntil;
      const c = verified ? target.certificate : undefined;
      return {
        token: target.subject.token, pool: target.subject.pool,
        proof: verified ? "담비 꼬리 · 분석 증명 확인됨" : "담비 꼬리 · 증명 확인 필요",
        reason: verified ? undefined : target.reason ?? "stale",
        risk: c ? labels[c.currentRisk] : "확인 불가",
        observedAt: c?.windowEnd, currentRiskAt: c?.currentRiskAt,
        basis: c ? `담비 기본 ${c.policyVersion}` : undefined,
        metrics: c ? {
          pass: percent(c.passCount, c.expectedCount), warn: percent(c.warnCount, c.expectedCount),
          unknown: percent(c.unknownCount, c.expectedCount), coverage: percent(c.expectedCount - c.unknownCount, c.expectedCount),
        } : undefined,
        uid: verified ? target.uid : undefined,
      };
    }),
    // The caller presents recipient/spender policies from transaction.reasons;
    // a token certificate supplies no recipient trust assertion.
    signingAuthorized: false,
  };
}

/** No HTML interpolation from remote evidence. */
export function renderKkori(container, verdict, now = Date.now()) {
  const view = describeKkori(verdict, now);
  container.replaceChildren();
  for (const asset of view.assets) {
    const card = container.ownerDocument.createElement("section");
    const lines = [asset.proof, `현재 자산 상태: ${asset.risk}`, `분석 풀: ${asset.pool}`];
    if (asset.metrics) lines.push(`정책 통과 ${asset.metrics.pass} · 경고 ${asset.metrics.warn} · 평가불가 ${asset.metrics.unknown}`, `기준: ${asset.basis}`, `관측 종료: ${new Date(asset.observedAt * 1000).toISOString()}`);
    else lines.push(`확인 상태: ${asset.reason}`);
    for (const text of lines) { const p = container.ownerDocument.createElement("p"); p.textContent = text; card.append(p); }
    container.append(card);
  }
  return view;
}

/**
 * A host calls this immediately before its own signature operation. It checks
 * again after UI approval, and requires a fresh review if the displayed result
 * changed. It never submits/signs a transaction or treats a proof as consent.
 */
export async function recheckAfterApproval(core, request, approvedVerdict, { signal, sameRequest, now = Date.now } = {}) {
  const blocked = (reason, verdict) => ({ readyForHostReview: false, reason, ...(verdict ? { verdict } : {}), signingAuthorized: false });
  // The host callback covers request, account, chain, and trust/config revision.
  // It must return a synchronous boolean: an unresolved Promise is not consent.
  const sameContext = () => {
    try {
      if (typeof sameRequest !== "function") return false;
      const result = sameRequest();
      // Misconfigured async callbacks are rejected and their rejection is observed.
      if (result && typeof result.then === "function") void Promise.resolve(result).catch(() => {});
      return result === true;
    } catch { return false; }
  };
  if (!sameContext()) return blocked("request_changed");
  const identity = verdict => {
    const m = verdict?.metadata;
    return m?.status === "available" && typeof m.requestDigest === "string" && /^0x[0-9a-f]{64}$/i.test(m.requestDigest)
      && typeof m.policyVersion === "string" && m.policyVersion.length > 0 && typeof m.engineVersion === "string" && m.engineVersion.length > 0 ? JSON.stringify([m.requestDigest, m.policyVersion, m.engineVersion]) : undefined;
  };
  const reviewKey = verdict => JSON.stringify({
    decision: verdict.decision, source: verdict.source, enforcement: verdict.enforcement, reasons: verdict.reasons,
    scam: verdict.scam,
    assets: (verdict.kkori?.targets ?? []).map(t => ({ subject: t.subject, verification: t.verification, reason: t.reason,
      uid: t.uid, certificate: t.certificate, risk: t.risk, basis: t.basis })),
  });
  const freshAt = (verdict, time) => Number.isSafeInteger(time) && time >= 0 &&
    !(verdict.kkori?.targets ?? []).some(t => t.verification === "verified" &&
      (!Number.isSafeInteger(t.validUntil) || time >= t.validUntil));
  let approvedIdentity, approvedKey, reviewWasFresh, reviewExpiresAt;
  try {
    // Snapshot what the host approved before awaiting fresh RPC/policy results.
    approvedIdentity = identity(approvedVerdict);
    approvedKey = reviewKey(approvedVerdict);
    reviewWasFresh = freshAt(approvedVerdict, now());
    reviewExpiresAt = Math.min(...(approvedVerdict.kkori?.targets ?? []).filter(t => t.verification === "verified").map(t => t.validUntil));
  } catch { return blocked("invalid_review"); }
  if (approvedIdentity === undefined) return blocked("unverifiable_review");
  if (signal?.aborted) return blocked("aborted");
  const fresh = await core.check(request, { signal });
  if (signal?.aborted) return blocked("aborted", fresh);
  if (!sameContext()) return blocked("request_changed", fresh);
  let changed, expired;
  try {
    changed = identity(fresh) !== approvedIdentity || reviewKey(fresh) !== approvedKey;
    const time = now();
    expired = !freshAt(fresh, time);
    reviewWasFresh = reviewWasFresh && time < reviewExpiresAt;
  } catch { return blocked("invalid_review", fresh); }
  const reason = changed ? "result_changed" : !reviewWasFresh ? "review_expired" : expired ? "stale"
    : fresh.source !== "evaluated" ? "evaluation_unavailable" : fresh.decision === "deny" ? "policy_denied" : undefined;
  return { readyForHostReview: reason === undefined, reason, verdict: fresh, signingAuthorized: false };
}
