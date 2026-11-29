import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { createServer as createTcpServer } from "node:net";
import { spawn } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { once } from "node:events";
import { submitPrepared, inspectReceipt } from "../issuer.mjs";
import { encodeAbi, decodeAbi, selector } from "../../../packages/core/dist/adapters/kkori/codec.js";

export const EAS = "0x4200000000000000000000000000000000000021";
export const REGISTRY = "0x4200000000000000000000000000000000000020";
export const hex = value => `0x${BigInt(value).toString(16)}`;
const artifactUrl = new URL("../fixtures/eas-1.4.0/artifacts.json", import.meta.url);
async function freePort() {
  const socket = createTcpServer(); socket.listen(0, "127.0.0.1"); await once(socket, "listening");
  const port = socket.address().port;
  await new Promise((resolve, reject) => socket.close(error => error ? reject(error) : resolve()));
  return port;
}

/** Owned, fresh, loopback-only node with genuine pinned upstream EAS runtime. */
export async function createEasHarness(t) {
  const upstream = JSON.parse(await readFile(artifactUrl, "utf8"));
  assert.equal(upstream.packageVersion, "1.9.0");
  assert.equal(upstream.sourceCommit, "3683c3ec9383091eebd6f183e67b485e09a53dd7");
  for (const artifact of Object.values(upstream.contracts)) {
    assert.equal(createHash("sha256").update(Buffer.from(artifact.creationBytecode.slice(2), "hex")).digest("hex"), artifact.creationBytecodeSha256);
  }
  const port = await freePort();
  const child = spawn("anvil", ["--host", "127.0.0.1", "--port", String(port), "--chain-id", "91342",
    "--timestamp", "1700000000", "--accounts", "2", "--silent"], { stdio: ["ignore", "ignore", "pipe"] });
  let launchError;
  child.on("error", error => { launchError = error; });
  // Drain bounded subprocess output without exposing development keys or endpoint details.
  child.stderr.on("data", () => {});
  t.after(async () => {
    if (child.exitCode === null && child.signalCode === null) {
      const exited = once(child, "exit"); child.kill("SIGTERM");
      await Promise.race([exited, delay(2000).then(() => { if (child.exitCode === null) child.kill("SIGKILL"); })]);
    }
  });
  const endpoint = `http://127.0.0.1:${port}`;
  let requestId = 0;
  const calls = [];
  async function rpc(method, params = [], signal) {
    calls.push({ method, params: structuredClone(params) });
    const id = ++requestId;
    const response = await fetch(endpoint, { method: "POST", redirect: "error",
      headers: { "content-type": "application/json" }, signal: signal ?? AbortSignal.timeout(10_000),
      body: JSON.stringify({ jsonrpc: "2.0", id, method, params }) });
    assert.equal(response.status, 200);
    const body = await response.json(); assert.equal(body.id, id);
    if (body.error) throw new Error(`Local Anvil ${method}: ${body.error.code} ${body.error.message}`);
    return body.result;
  }
  let ready = false;
  for (let attempt = 0; attempt < 100; attempt++) {
    if (launchError) throw new Error("The EAS integration test requires anvil on PATH.");
    if (child.exitCode !== null) throw new Error("The isolated Anvil process exited before startup.");
    try { ready = /anvil/i.test(await rpc("web3_clientVersion")); if (ready) break; } catch { /* startup race */ }
    await delay(30);
  }
  assert.equal(ready, true, "isolated Anvil startup");
  assert.equal(BigInt(await rpc("eth_chainId")), 91342n);
  const [attester, outsider] = (await rpc("eth_accounts")).map(address => address.toLowerCase());
  async function receipt(hash) {
    for (let attempt = 0; attempt < 100; attempt++) {
      const r = await rpc("eth_getTransactionReceipt", [hash]);
      if (r) return r;
      await delay(10);
    }
    throw new Error("Local receipt timeout.");
  }
  async function deploy(bytecode) {
    const r = await receipt(await rpc("eth_sendTransaction", [{ from: attester, data: bytecode, gas: "0xb71b00" }]));
    assert.equal(r.status, "0x1", "upstream constructor must succeed");
    assert.ok(r.contractAddress);
    return rpc("eth_getCode", [r.contractAddress, "latest"]);
  }
  // Run the actual constructors first. The EAS immutable registry pointer is
  // bound to REGISTRY before copying its genuine runtime to the GIWA address.
  const registryCode = await deploy(upstream.contracts.SchemaRegistry.creationBytecode);
  await rpc("anvil_setCode", [REGISTRY, registryCode]);
  const easCode = await deploy(upstream.contracts.EAS.creationBytecode + encodeAbi(["address"], [REGISTRY]).slice(2));
  await rpc("anvil_setCode", [EAS, easCode]);
  await rpc("anvil_mine", ["0x1"]);
  for (const [address, code, version] of [[EAS, easCode, upstream.contracts.EAS.version], [REGISTRY, registryCode, upstream.contracts.SchemaRegistry.version]]) {
    assert.equal(await rpc("eth_getCode", [address, "latest"]), code);
    assert.equal(decodeAbi(["string"], await rpc("eth_call", [{ to: address, data: selector("version()") }, "latest"]))[0], version);
  }
  assert.equal(decodeAbi(["address"], await rpc("eth_call", [{ to: EAS, data: selector("getSchemaRegistry()") }, "latest"]))[0], REGISTRY);
  async function finalize(included) {
    for (let attempt = 0; attempt < 9; attempt++) {
      const anchor = await rpc("eth_getBlockByNumber", ["finalized", false]);
      if (BigInt(anchor.number) >= BigInt(included.blockNumber)) return anchor;
      await rpc("anvil_mine", ["0x20"]);
    }
    throw new Error("Local finality did not advance.");
  }
  let clockMs = 0;
  async function syncClock() {
    const latest = await rpc("eth_getBlockByNumber", ["latest", false]);
    clockMs = Number(BigInt(latest.timestamp)) * 1000; return latest;
  }
  const transitions = [];
  async function send(prepared, expectedStatus = "0x1") {
    await syncClock();
    const hash = await submitPrepared(prepared, { rpc, now: () => clockMs,
      signer: { getAddress: async () => prepared.from,
        sendTransaction: tx => rpc("eth_sendTransaction", [{ from: tx.from, to: tx.to, data: tx.data, value: hex(tx.value), gas: "0xb71b00" }]) },
      onState: async state => { transitions.push(state.status); } });
    const included = await receipt(hash); assert.equal(included.status, expectedStatus);
    if (expectedStatus === "0x1") {
      await finalize(included);
      assert.equal((await inspectReceipt(hash, { rpc })).status, "finalized");
    } else assert.equal((await inspectReceipt(hash, { rpc })).status, "reverted");
    await syncClock(); return included;
  }

  function signer(account = attester) {
    return { getAddress: async () => account, sendTransaction: async tx => rpc("eth_sendTransaction", [{
      from: account, to: tx.to, data: tx.data, value: hex(tx.value), gas: "0xb71b00",
      ...(tx.nonce === undefined ? {} : { nonce: hex(tx.nonce) }),
    }]) };
  }
  return { upstream, endpoint, rpc, calls, attester, outsider, registryCode, easCode,
    receipt, finalize, syncClock, send, signer, transitions, get clockMs() { return clockMs; } };
}
