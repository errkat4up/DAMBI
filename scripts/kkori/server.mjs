import { execFileSync, spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import { loadNoditConfig } from "./rpc.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const args = process.argv.slice(2);
const env = { ...process.env };
if (["sync-once", "fetch-seed"].includes(args[0])) {
  let path;
  try { path = execFileSync("git", ["config", "--local", "--get", "dambi.privateRpcConfig"], { cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim(); }
  catch { throw new Error("Set local Git dambi.privateRpcConfig before synchronizing"); }
  const config = await loadNoditConfig(path);
  // Only the intended server process receives the selected private RPC URL.
  env.GIWA_RPC_HTTP_URL = config.url;
}
const child = spawn("cargo", ["run", "--locked", "--manifest-path", "crates/policy-server/Cargo.toml", "-p", "kkori-server", "--", ...args], { cwd: root, env, stdio: "inherit" });
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => child.kill(signal));
child.once("error", () => { console.error("Could not start Kkori server"); process.exitCode = 1; });
child.once("exit", code => { process.exitCode = code ?? 1; });
