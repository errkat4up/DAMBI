import { spawnSync } from "node:child_process";
import { readFile, readdir } from "node:fs/promises";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../../", import.meta.url));
const suites = JSON.parse(await readFile(new URL("./test-suites.json", import.meta.url), "utf8"));
const selected = process.argv.slice(2);
if (!selected.length || selected.some((name) => name !== "--inventory" && !Object.hasOwn(suites, name))) {
  throw new Error("Usage: node scripts/sdk/run-tests.mjs runtime|adapters|wasm-fixtures|anvil|--inventory");
}

async function discover(dir) {
  const files = [];
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) files.push(...await discover(path));
    else if (entry.name.endsWith(".test.mjs")) files.push(relative(root, path).replaceAll("\\", "/"));
  }
  return files;
}

// All package tests belong to exactly one suite. Special build prerequisites
// stay explicit; newly added test files cannot silently escape normal CI.
const registered = Object.values(suites).flat();
if (new Set(registered).size !== registered.length) throw new Error("Duplicate SDK test registration");
const actual = (await discover(join(root, "packages/core/tests"))).sort();
const declared = registered.filter((path) => path.startsWith("packages/core/tests/")).sort();
if (JSON.stringify(actual) !== JSON.stringify(declared)) {
  throw new Error(`SDK test inventory mismatch: ${JSON.stringify({
    unregistered: actual.filter((path) => !declared.includes(path)),
    missing: declared.filter((path) => !actual.includes(path)),
  })}`);
}
if (selected.includes("--inventory")) console.log(`SDK test inventory: ${actual.length} files, no omissions or duplicates`);
for (const suite of new Set(selected.filter((name) => name !== "--inventory"))) {
  for (const file of suites[suite]) {
    console.log(`[${suite}] ${file}`);
    const result = spawnSync(process.execPath, ["--test", "--test-reporter=tap", file], {
      cwd: root, env: process.env, encoding: "utf8", maxBuffer: 16 * 1024 * 1024,
    });
    process.stdout.write(result.stdout ?? "");
    process.stderr.write(result.stderr ?? "");
    if (result.error) throw result.error;
    // Node counts an empty test file as one passing file-level test. Require
    // an actual named case as well as a nonzero TAP test total.
    const hasCases = [...result.stdout.matchAll(/^# Subtest: (.+)$/gm)].some((match) => {
      const name = match[1].replaceAll("\\", "/");
      return name !== file && name !== join(root, file).replaceAll("\\", "/");
    });
    if (!hasCases || result.status !== 0 || !/^# tests [1-9]\d*$/m.test(result.stdout)
        || !["fail", "cancelled", "skipped", "todo"].every((name) => new RegExp(`^# ${name} 0$`, "m").test(result.stdout))) {
      throw new Error(`${file} must run nonempty tests without skips or failures`);
    }
  }
}
