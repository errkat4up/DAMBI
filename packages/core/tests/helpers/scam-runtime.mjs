import { ownConfig, initializeOwnedCore } from "../../dist/runtime/core-runtime.js";
import { CoreError } from "../../dist/types/errors.js";
import { copyJson } from "../../dist/runtime/json.js";
import { invoke } from "../../dist/runtime/bridge.js";

/**
 * Non-public test harness. The explicit module must be a separately built real
 * WASM with scam-test-fixtures; standard binaries do not expose the installer.
 * Never exported by the package entry points or accepted by createCore config.
 */
export async function initializeCoreForScamTest(
  input,
  fixture,
  module,
) {
  const config = ownConfig(input);
  const { core, native } = await initializeOwnedCore(config, undefined, async () => module);
  if (typeof native.install_scam_fixture !== "function") {
    core.dispose();
    throw new CoreError("NOT_IMPLEMENTED", "This WASM was not built with explicit scam test fixtures.");
  }
  const installFixture = (nextFixture) => {
    if (!config.scam || typeof native.install_scam_fixture !== "function") {
      throw new CoreError("NOT_IMPLEMENTED", "This WASM was not built with explicit scam test fixtures.");
    }
    const copied = JSON.stringify(copyJson(nextFixture, "INVALID_CONFIG", config.scam.limits.maxBundleBytes));
    invoke(() => native.install_scam_fixture(copied, config.now()));
  };
  try { if (config.scam) installFixture(fixture); }
  catch (error) { core.dispose(); throw error; }
  return { core, installFixture };
}
