import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

// The fixture-enabled WASM never replaces dist/runtime/wasm or the product pkg.
const root = fileURLToPath(new URL("../../", import.meta.url));
const result = spawnSync("wasm-pack", [
  "build", "crates/dambi-core-wasm", "--target", "web", "--release",
  "--out-dir", "pkg-scam-test", "--out-name", "dambi_core", "--locked", "--features", "scam-test-fixtures",
], { cwd: root, env: { ...process.env, CARGO_PROFILE_RELEASE_OPT_LEVEL: "z" }, stdio: "inherit" });
if (result.error) throw result.error;
if (result.status !== 0) throw new Error(`Fixture WASM build failed (${result.signal ?? result.status})`);
