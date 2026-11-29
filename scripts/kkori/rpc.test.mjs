import test from "node:test";
import assert from "node:assert/strict";
import { createReadRpc } from "./rpc.mjs";

test("preflight transport cannot submit transactions and never exposes endpoint/provider errors", async () => {
  let calls = 0;
  const rpc = createReadRpc({ url: "https://example.invalid/private-token", fetchImpl: async () => { calls++; throw new Error("https://example.invalid/private-token"); } });
  await assert.rejects(rpc("eth_sendRawTransaction", ["0x01"]), /^Error: RPC method is not read-only$/);
  assert.equal(calls, 0);
  await assert.rejects(rpc("eth_chainId", []), /^Error: Read-only RPC failed: eth_chainId$/);
});

test("preflight transport binds response ID and caps response bytes", async () => {
  const rpc = createReadRpc({ url: "https://example.invalid", fetchImpl: async () => new Response(JSON.stringify({ jsonrpc: "2.0", id: 99, result: "0x164ce" })) });
  await assert.rejects(rpc("eth_chainId", []));
  const oversized = createReadRpc({ url: "https://example.invalid", maxResponseBytes: 10, fetchImpl: async () => new Response("x".repeat(11)) });
  await assert.rejects(oversized("eth_chainId", []));
});

test("issuance nonce and reconciliation queries remain read-only and cannot redirect", async () => {
  const rpc = createReadRpc({ url: "https://example.invalid", fetchImpl: async (_url, options) => {
    assert.equal(options.redirect, "error");
    const request = JSON.parse(options.body);
    return new Response(JSON.stringify({ jsonrpc: "2.0", id: request.id, result: "0x1" }));
  } });
  assert.equal(await rpc("eth_getTransactionCount", ["0x1", "pending"]), "0x1");
  assert.equal(await rpc("eth_getTransactionByHash", ["0x1"]), "0x1");
  assert.equal(await rpc("eth_estimateGas", [{ from: "0x1", value: "0x0" }]), "0x1");
  assert.equal(await rpc("eth_getBalance", ["0x1", "latest"]), "0x1");
  await assert.rejects(rpc("eth_sendTransaction", [{}]), /not read-only/);
});

test("operator cancellation aborts an in-flight read and prevents later requests", async () => {
  const controller = new AbortController();
  let calls = 0, entered;
  const started = new Promise(resolve => { entered = resolve; });
  const rpc = createReadRpc({ url: "https://example.invalid/private-token", signal: controller.signal,
    fetchImpl: async (_url, options) => {
      calls++; entered();
      return new Promise((_resolve, reject) => options.signal.addEventListener("abort", () => reject(Error("private-token")), { once: true }));
    } });
  const pending = rpc("eth_chainId", []);
  await started;
  controller.abort();
  await assert.rejects(pending, /^Error: Read-only RPC failed: eth_chainId$/);
  await assert.rejects(rpc("eth_chainId", []), /^Error: Read-only RPC failed: eth_chainId$/);
  assert.equal(calls, 1);
});
