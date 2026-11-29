// One local wallet review. Browser wallets own keys; this process never signs.
import { createServer } from "node:http";
import { randomBytes, timingSafeEqual } from "node:crypto";
import { mkdir, open, readFile, rename, unlink, lstat } from "node:fs/promises";
import { isAbsolute, join } from "node:path";
import { once } from "node:events";
import { validatePreparedTransaction } from "./issuer.mjs";
import { decodeAbi, decodeCertificate, isAddress, isHash, schemaUid, selector, ZERO_HASH } from "../../packages/core/dist/adapters/kkori/codec.js";

const CHAIN = 91342, CHAIN_HEX = "0x164ce";
const quantity = value => typeof value === "string" && /^0x(?:0|[1-9a-f][0-9a-f]*)(?![\s\S])/i.test(value);
const hex = value => `0x${BigInt(value).toString(16)}`;
const equal = (a, b) => typeof a === "string" && typeof b === "string" && a.toLowerCase() === b.toLowerCase();
const requireValue = (condition, message) => { if (!condition) throw new Error(message); };
const safeError = (message, hash) => Object.assign(new Error(message), { code: "WALLET_RESULT_UNKNOWN", ...(hash ? { transactionHash: hash } : {}) });

async function atomicJson(path, value, dir) {
  const temporary = `${path}.${randomBytes(12).toString("hex")}.tmp`;
  try {
    const file = await open(temporary, "wx", 0o600);
    try { await file.writeFile(JSON.stringify(value)); await file.sync(); } finally { await file.close(); }
    await rename(temporary, path);
    const directory = await open(dir, "r");
    try { await directory.sync(); } finally { await directory.close(); }
  } finally { await unlink(temporary).catch(() => {}); }
}

/**
 * Returns {url, signer, close, status()}. Serve URL only in a normal browser with
 * the user's selected wallet extension. One request per stateDir; existing or
 * ambiguous journals are inspectable, but can never be resent by this bridge.
 */
export async function createWalletBridge({ attester, rpc: request, stateDir }) {
  requireValue(isAddress(attester) && typeof request === "function" && typeof stateDir === "string"
    && isAbsolute(stateDir), "Invalid wallet bridge configuration");
  const issuer = attester.toLowerCase();
  await mkdir(stateDir, { recursive: true, mode: 0o700 });
  const directory = await lstat(stateDir);
  requireValue(directory.isDirectory() && !directory.isSymbolicLink() && (directory.mode & 0o077) === 0,
    "Wallet state directory must be private (0700)");
  const lockPath = join(stateDir, "wallet-bridge.lock"), journalPath = join(stateDir, "wallet-request.json");
  let lock;
  try { lock = await open(lockPath, "wx", 0o600); }
  catch { throw new Error("Wallet bridge already exists or needs crash reconciliation"); }
  const rpc = async (method, params) => {
    try { return structuredClone(await request(method, params)); }
    catch { throw new Error(`Wallet verification RPC failed: ${method}`); }
  };
  const capability = randomBytes(32).toString("hex");
  let current, used = false, closed = false, settle, origin, preparingDone;
  const tokenMatches = input => typeof input === "string" && /^[0-9a-f]{64}(?![\s\S])/.test(input)
    && timingSafeEqual(Buffer.from(input), Buffer.from(capability));
  const persist = next => atomicJson(journalPath, next, stateDir);
  const publicState = () => structuredClone(current ?? { status: used ? "preparing" : "idle", attester: issuer, chainId: CHAIN });
  const failPending = async (reason, hash) => {
    if (current) {
      current = { ...current, status: "unknown", reason, ...(hash ? { transactionHash: hash } : {}) };
      try { await persist(current); } catch { current.reason = "journal_failure"; }
    }
    settle?.reject(safeError("Wallet outcome requires reconciliation; do not resend", hash));
    settle = undefined;
  };
  let server;
  try {
    try {
      const journal = await lstat(journalPath);
      requireValue(journal.isFile() && !journal.isSymbolicLink() && (journal.mode & 0o077) === 0 && journal.size <= 1_100_000,
        "Invalid existing wallet journal");
      current = JSON.parse(await readFile(journalPath, "utf8")); used = true;
      requireValue(current?.formatVersion === 1 && current.attester === issuer && current.chainId === CHAIN,
        "Existing wallet journal does not match this issuer");
      if (current.status !== "submitted") {
        current = { ...current, status: "unknown", reason: "restarted_request" };
        await persist(current);
      }
    } catch (error) { if (error.code !== "ENOENT") throw error; }

    const assets = await Promise.all(["wallet-bridge.html", "wallet-bridge-ui.mjs", "wallet-bridge.css"].map(async name =>
      [name, await readFile(new URL(name, import.meta.url))]));
    const assetMap = new Map(assets);
    async function knownTransaction(hash) {
      const chain = await rpc("eth_chainId", []);
      requireValue(quantity(chain) && BigInt(chain) === BigInt(CHAIN), "Wallet RPC chain mismatch");
      let sent;
      for (let i = 0; i < 6; i++) {
        sent = await rpc("eth_getTransactionByHash", [hash]);
        if (sent) break;
        if (i < 5) await new Promise(resolve => setTimeout(resolve, 250));
      }
      const tx = current.transaction;
      requireValue(sent && equal(sent.hash, hash) && equal(sent.from, tx.from) && equal(sent.to, tx.to)
        && equal(sent.input, tx.data) && quantity(sent.nonce) && BigInt(sent.nonce) === BigInt(tx.nonce)
        && quantity(sent.value) && BigInt(sent.value) === 0n && quantity(sent.chainId)
        && BigInt(sent.chainId) === BigInt(CHAIN), "Wallet transaction differs from the reserved request");
    }
    const json = (res, status, value) => { res.writeHead(status, { "Content-Type": "application/json" }); res.end(JSON.stringify(value)); };
    server = createServer(async (req, res) => {
      res.setHeader("Cache-Control", "no-store");
      res.setHeader("Referrer-Policy", "no-referrer");
      res.setHeader("X-Content-Type-Options", "nosniff");
      res.setHeader("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'");
      if (closed || req.headers.host !== new URL(origin).host || req.socket.remoteAddress !== "127.0.0.1") return json(res, 403, { error: "wrong_host" });
      // The public shell may be opened from an external link or browser tool.
      // This exception never applies to assets, frames, or capability APIs.
      const topLevelNavigation = req.method === "GET" && req.url === "/"
        && req.headers["sec-fetch-mode"] === "navigate" && req.headers["sec-fetch-dest"] === "document";
      if (req.headers.referer && !topLevelNavigation) {
        try { if (new URL(req.headers.referer).origin !== origin) return json(res, 403, { error: "wrong_referrer" }); }
        catch { return json(res, 403, { error: "wrong_referrer" }); }
      }
      const path = req.url;
      if (req.method === "GET" && ["/", "/wallet-bridge-ui.mjs", "/wallet-bridge.css"].includes(path)) {
        if (req.headers["sec-fetch-site"] === "cross-site" && !topLevelNavigation) return json(res, 403, { error: "cross_site" });
        const name = path === "/" ? "wallet-bridge.html" : path.slice(1);
        res.writeHead(200, { "Content-Type": name.endsWith(".html") ? "text/html; charset=utf-8"
          : name.endsWith(".css") ? "text/css; charset=utf-8" : "text/javascript; charset=utf-8" });
        res.end(assetMap.get(name)); return;
      }
      if (req.method !== "POST" || !["/status", "/claim", "/result"].includes(path)) return json(res, 404, { error: "not_found" });
      if (req.headers.origin !== origin || !tokenMatches(req.headers["x-kkori-token"])
        || req.headers["content-type"] !== "application/json"
        || req.headers["sec-fetch-site"] && req.headers["sec-fetch-site"] !== "same-origin") {
        return json(res, 403, { error: "invalid_session" });
      }
      try {
        let size = 0; const chunks = [];
        for await (const chunk of req) { size += chunk.length; if (size > 2048) return json(res, 413, { error: "body_too_large" }); chunks.push(chunk); }
        const body = JSON.parse(Buffer.concat(chunks).toString("utf8"));
        requireValue(body && typeof body === "object" && !Array.isArray(body), "Invalid body");
        if (path === "/status") { requireValue(Object.keys(body).length === 0, "Invalid status body"); return json(res, 200, publicState()); }
        if (!current || body.requestId !== current.requestId) return json(res, 409, { error: "request_changed" });
        if (path === "/claim") {
          if (current.status !== "review_ready") return json(res, 409, { error: "already_claimed_or_unknown" });
          requireValue(Object.keys(body).sort().join() === "account,chainId,requestId"
            && equal(body.account, issuer) && body.chainId === CHAIN_HEX, "Wallet account or chain mismatch");
          if (Date.now() >= current.reviewDeadlineMs) {
            await failPending("review_expired"); return json(res, 409, { error: "review_expired" });
          }
          // Reserve the only wallet invocation before any asynchronous persistence.
          current = { ...current, status: "claiming" };
          try {
            const nonce = await rpc("eth_getTransactionCount", [issuer, "pending"]);
            if (!quantity(nonce) || BigInt(nonce) !== BigInt(current.transaction.nonce)) {
              await failPending("nonce_changed"); return json(res, 409, { error: "nonce_changed" });
            }
            if (closed || Date.now() >= current.reviewDeadlineMs) {
              await failPending("review_expired"); return json(res, 409, { error: "review_expired" });
            }
            current = { ...current, status: "awaiting_wallet" };
            await persist(current);
          } catch { await failPending("claim_verification_failed"); return json(res, 503, { error: "claim_verification_failed" }); }
          return json(res, 200, { requestId: current.requestId, transaction: current.transaction, reviewDeadlineMs: current.reviewDeadlineMs });
        }
        if (current.status !== "awaiting_wallet") return json(res, 409, { error: "not_awaiting_wallet" });
        const keys = Object.keys(body).sort().join();
        requireValue(keys === "requestId,transactionHash" || keys === "error,requestId", "Invalid wallet result");
        current = { ...current, status: "verifying" }; // Concurrent result posts cannot settle twice.
        if (body.error !== undefined) {
          await failPending("wallet_rejected_or_interrupted"); return json(res, 200, publicState());
        }
        const hash = body.transactionHash;
        if (!isHash(hash) || hash === ZERO_HASH) { await failPending("invalid_wallet_hash"); return json(res, 400, { error: "invalid_wallet_hash" }); }
        try {
          await knownTransaction(hash);
          current = { ...current, status: "submitted", transactionHash: hash.toLowerCase() };
          await persist(current);
          settle?.resolve(hash.toLowerCase()); settle = undefined;
          return json(res, 200, publicState());
        } catch {
          await failPending("transaction_unverified", hash.toLowerCase());
          return json(res, 409, publicState());
        }
      } catch { return json(res, 400, { error: "invalid_request" }); }
    });
    server.requestTimeout = 15_000;
    server.headersTimeout = 10_000;
    server.listen(0, "127.0.0.1"); await once(server, "listening");
    origin = `http://127.0.0.1:${server.address().port}`;
  } catch (error) {
    server?.close(); await lock.close(); await unlink(lockPath).catch(() => {}); throw error;
  }

  const signer = Object.freeze({
    getAddress: async () => issuer,
    async sendTransaction(input) {
      if (used || closed) throw new Error("Wallet request already exists; reconcile it without resending");
      used = true;
      let preparationFinished;
      preparingDone = new Promise(resolve => { preparationFinished = resolve; });
      try {
        input = structuredClone(input);
        requireValue(input && Object.keys(input).every(k => ["chainId", "from", "to", "data", "value", "nonce"].includes(k))
          && input.chainId === CHAIN && equal(input.from, issuer) && (input.value === 0n || input.value === "0x0"), "Invalid wallet transaction");
        const operation = typeof input.data === "string" && input.data.startsWith(selector("register(string,address,bool)")) ? "register" : "attest";
        const { tx, expirationTimeMs } = validatePreparedTransaction({ operation, chainId: CHAIN,
          from: issuer, to: input.to, data: input.data, value: "0x0" });
        const chain = await rpc("eth_chainId", []);
        requireValue(quantity(chain) && BigInt(chain) === BigInt(CHAIN), "Unexpected RPC chain");
        const supplied = input.nonce;
        const nonce = supplied === undefined ? await rpc("eth_getTransactionCount", [issuer, "pending"])
          : typeof supplied === "bigint" && supplied >= 0n ? hex(supplied) : supplied;
        requireValue(quantity(nonce) && BigInt(nonce) < (1n << 64n) - 1n, "Invalid reserved nonce");
        const transaction = { chainId: CHAIN_HEX, from: issuer, to: tx.to, data: tx.data, value: "0x0", nonce: hex(nonce) };
        const estimate = await rpc("eth_estimateGas", [transaction]);
        requireValue(quantity(estimate) && BigInt(estimate) > 0n && BigInt(estimate) <= 30_000_000n, "Invalid gas estimate");
        // Display the measured estimate; let the selected wallet price the fees.
        const now = Date.now(), reviewDeadlineMs = Math.min(now + 15 * 60_000, expirationTimeMs ?? Infinity);
        requireValue(now < reviewDeadlineMs, "Prepared wallet request expired");
        let certificate;
        if (operation === "attest") {
          const [, , , , payload] = decodeAbi(["address", "uint64", "bool", "bytes32", "bytes", "uint256"], `0x${tx.data.slice(10 + 192)}`);
          certificate = decodeCertificate(payload);
        }
        const ready = { formatVersion: 1, requestId: randomBytes(16).toString("hex"), status: "review_ready", operation,
          attester: issuer, chainId: CHAIN, schemaUid: schemaUid(), transaction, gasEstimate: hex(estimate),
          createdAtMs: now, reviewDeadlineMs, ...(certificate ? { certificate, expirationTimeSec: expirationTimeMs / 1000 } : {}) };
        requireValue(!closed, "Wallet bridge was closed during preparation");
        await persist(ready);
        current = ready;
        if (closed) { await failPending("bridge_closed"); throw new Error("Wallet bridge was closed during preparation"); }
        preparationFinished();
        return await new Promise((resolve, reject) => { settle = { resolve, reject }; });
      } catch (error) {
        preparationFinished();
        if (!current) current = { formatVersion: 1, status: "unknown", reason: "preparation_failed", attester: issuer, chainId: CHAIN };
        throw error;
      }
    },
  });
  return Object.freeze({
    url: `${origin}/#${capability}`, signer, status: publicState,
    async close() {
      if (closed) return; closed = true;
      await preparingDone;
      if (settle) await failPending("bridge_closed");
      server.closeAllConnections();
      await new Promise(resolve => server.close(resolve));
      await lock.close(); await unlink(lockPath).catch(() => {});
    },
  });
}
