import { readFile } from "node:fs/promises";

const READ_METHODS = new Set([
  "eth_chainId", "eth_getBlockByNumber", "eth_getBlockByHash", "eth_getLogs",
  "eth_getCode", "eth_getStorageAt", "eth_call", "eth_getTransactionReceipt",
  "eth_getTransactionCount", "eth_getTransactionByHash",
  "eth_estimateGas", "eth_getBalance",
]);

/** Read data, never source a shell file or return credentials in error messages. */
export async function loadNoditConfig(path) {
  let input;
  try { input = await readFile(path, "utf8"); }
  catch { throw new Error("Cannot read private Nodit configuration"); }
  const result = new Map();
  for (const line of input.split(/\r?\n/)) {
    const match = line.match(/^\s*(?:export\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.*?)\s*$/);
    if (!match) continue;
    let value = match[2];
    if ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'"))) value = value.slice(1, -1);
    if (result.has(match[1])) throw new Error("Duplicate private configuration variable");
    result.set(match[1], value);
  }
  let url;
  try { url = new URL(result.get("NODIT_GIWA_SEPOLIA_HTTPS_URL")); }
  catch { throw new Error("Missing GIWA HTTPS configuration"); }
  if (url.protocol !== "https:" || url.hostname !== "giwa-sepolia.nodit.io" || url.username || url.password) {
    throw new Error("Private configuration is not a Nodit GIWA HTTPS endpoint");
  }
  return { url: url.href };
}

/** Private endpoint stays in closure. Errors never contain URL/provider text. */
export function createReadRpc({ url, fetchImpl = fetch, timeoutMs = 10_000, maxResponseBytes = 2_000_000, signal }) {
  let id = 0;
  return async (method, params) => {
    if (!READ_METHODS.has(method)) throw new Error("RPC method is not read-only");
    const requestId = ++id;
    try {
      signal?.throwIfAborted();
      const timeout = AbortSignal.timeout(timeoutMs);
      const response = await fetchImpl(url, {
        method: "POST", headers: { "content-type": "application/json" },
        redirect: "error",
        body: JSON.stringify({ jsonrpc: "2.0", id: requestId, method, params }),
        signal: signal ? AbortSignal.any([signal, timeout]) : timeout,
      });
      if (!response.ok || !response.body) throw new Error();
      const reader = response.body.getReader();
      const chunks = []; let size = 0;
      try {
        for (;;) {
          const { done, value } = await reader.read(); if (done) break;
          size += value.byteLength;
          if (size > maxResponseBytes) { await reader.cancel(); throw new Error(); }
          chunks.push(value);
        }
      } finally { reader.releaseLock(); }
      const body = JSON.parse(Buffer.concat(chunks).toString("utf8"));
      if (body.id !== requestId || body.jsonrpc !== "2.0" || body.error || !("result" in body)) throw new Error();
      return body.result;
    } catch { throw new Error(`Read-only RPC failed: ${method}`); }
  };
}
