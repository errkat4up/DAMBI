import { execFileSync } from "node:child_process";
import { readFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { loadNoditConfig, createReadRpc } from "./rpc.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const args = process.argv.slice(2);
if (args.length > 2 || (args.length && args[0] !== "--private-config") || args.length === 1) {
  throw new Error("Usage: node scripts/kkori/preflight.mjs [--private-config PATH]");
}
let configPath = args[1];
if (!configPath) {
  try { configPath = execFileSync("git", ["config", "--local", "--get", "dambi.privateRpcConfig"], { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim(); }
  catch { throw new Error("Configure dambi.privateRpcConfig or pass --private-config"); }
}
const rpc = createReadRpc(await loadNoditConfig(configPath));
const hash = (value) => `0x${createHash("sha256").update(Buffer.from(value.slice(2), "hex")).digest("hex")}`;
const address = (value) => {
  if (typeof value !== "string" || !/^0x0{24}[0-9a-fA-F]{40}$/.test(value)) throw new Error("Invalid address result");
  return `0x${value.slice(-40).toLowerCase()}`;
};
const quantity = (value) => { if (!/^0x[0-9a-f]+$/i.test(value)) throw new Error("Invalid quantity"); return BigInt(value); };
const storageSlot = "0x360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc";
const output = { network: "GIWA Sepolia", checks: [], readOnly: true };
const call = (to, data, block) => rpc("eth_call", [{ to, data }, block]);
try {
  const chainId = Number(quantity(await rpc("eth_chainId", [])));
  if (chainId !== 91342) throw new Error("Unexpected chain ID");
  output.chainId = chainId;
  const finalized = await rpc("eth_getBlockByNumber", ["finalized", false]);
  if (!finalized || !/^0x[0-9a-f]{64}$/i.test(finalized.hash)) throw new Error("Invalid finalized block");
  output.anchor = { number: quantity(finalized.number).toString(), hash: finalized.hash, timestamp: Number(quantity(finalized.timestamp)) };
  const block = finalized.number;
  for (const [name, contract] of [["EAS", "0x4200000000000000000000000000000000000021"], ["SchemaRegistry", "0x4200000000000000000000000000000000000020"]]) {
    const code = await rpc("eth_getCode", [contract, block]);
    if (!/^0x(?:[0-9a-f]{2})+$/i.test(code)) throw new Error("Missing contract code");
    const implementation = address(await rpc("eth_getStorageAt", [contract, storageSlot, block]));
    const implementationCode = await rpc("eth_getCode", [implementation, block]);
    if (!/^0x(?:[0-9a-f]{2})+$/i.test(implementationCode)) throw new Error("Missing implementation code");
    output.checks.push({ contract: name, address: contract, codeSha256: hash(code), implementation, implementationCodeSha256: hash(implementationCode) });
  }
  const fixture = JSON.parse(await readFile(new URL("../../fixtures/sdk/giwa-sf0/rpc-evidence.json", import.meta.url), "utf8"));
  const subject = fixture.observations.swap;
  const token0 = address(await call(subject.pool, "0x0dfe1681", block));
  const token1 = address(await call(subject.pool, "0xd21220a7", block));
  const factory = address(await call(subject.pool, "0xc45a0155", block));
  const pair = address(await call(factory, `0xe6a43905${token0.slice(2).padStart(64, "0")}${token1.slice(2).padStart(64, "0")}`, block));
  if (pair !== subject.pool || factory !== subject.factory || !subject.path.every((token) => token === token0 || token === token1)) throw new Error("Pool identity mismatch");
  const reserves = await call(subject.pool, "0x0902f1ac", block);
  if (!/^0x[0-9a-f]{192}$/i.test(reserves)) throw new Error("Invalid reserves");
  const decimals = [];
  for (const token of [token0, token1]) decimals.push(Number(quantity(await call(token, "0x313ce567", block))));
  if (decimals.some((value) => value < 0 || value > 255)) throw new Error("Invalid decimals");
  const from = quantity(block) - 999n;
  const logs = await rpc("eth_getLogs", [{ address: subject.pool, fromBlock: `0x${from.toString(16)}`, toBlock: block, topics: ["0xd78ad95fa46c994b6551d0da85fc275fe613ce37657fb8d5e3d130840159d822"] }]);
  if (!Array.isArray(logs)) throw new Error("Invalid log response");
  for (const log of logs) if (log.address?.toLowerCase() !== subject.pool || log.removed || quantity(log.blockNumber) < from || quantity(log.blockNumber) > quantity(block)) throw new Error("Unexpected log scope");
  output.pool = { address: subject.pool, factory, token0, token1, decimals, quote: subject.path[0], token: subject.path[1], reservesPresent: true, scannedBlocks: 1000, swapLogs: logs.length };
  const again = await rpc("eth_getBlockByNumber", [block, false]);
  if (again?.hash !== finalized.hash) throw new Error("Anchor changed during preflight");
  output.status = "verified";
  output.note = "Observed code fingerprints are inventory, not independently trusted deployment pins. A 1000-block scan does not establish long-history availability or calibrated policy thresholds.";
} catch (error) {
  output.status = "failed";
  output.reason = error instanceof Error && !error.message.includes("://") ? error.message : "Read-only preflight failed";
  process.exitCode = 1;
}
console.log(JSON.stringify(output, null, 2));
