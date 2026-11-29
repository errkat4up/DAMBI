import assert from "node:assert/strict";
import { test } from "node:test";
import { mkdtemp, mkdir, writeFile, copyFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";

async function fixture(t, suites, files) {
  const root = await mkdtemp(join(tmpdir(), "dambi-test-inventory-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, "scripts/sdk"), { recursive: true });
  await mkdir(join(root, "packages/core/tests"), { recursive: true });
  await copyFile(new URL("./run-tests.mjs", import.meta.url), join(root, "scripts/sdk/run-tests.mjs"));
  await writeFile(join(root, "scripts/sdk/test-suites.json"), JSON.stringify(suites));
  for (const [file, content] of Object.entries(files)) await writeFile(join(root, file), content);
  const env = { ...process.env };
  delete env.NODE_TEST_CONTEXT; // Child is a separate runner, not a nested test worker.
  return (...args) => spawnSync(process.execPath, [join(root, "scripts/sdk/run-tests.mjs"), ...args], { encoding: "utf8", env });
}
const path = "packages/core/tests/example.test.mjs";
const passing = 'import { test } from "node:test"; test("runs", () => {});';

test("catalog rejects unregistered, missing and duplicate package tests", async (t) => {
  for (const [suites, files, message] of [
    [{ runtime: [] }, { [path]: passing }, /unregistered/],
    [{ runtime: [path] }, {}, /missing/],
    [{ runtime: [path], adapters: [path] }, { [path]: passing }, /Duplicate/],
  ]) {
    const run = await fixture(t, suites, files);
    const result = run("--inventory");
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, message);
  }
});

test("runner accepts executed tests but rejects failures, skipped and empty suites", async (t) => {
  for (const [content, succeeds] of [
    [passing, true],
    ['import { test } from "node:test"; test("fails", () => { throw new Error("failure"); });', false],
    ['import { test } from "node:test"; test.skip("skipped", () => {});', false],
    ['console.log("no cases");', false],
  ]) {
    const run = await fixture(t, { runtime: [path] }, { [path]: content });
    const result = run("runtime");
    assert.equal(result.status === 0, succeeds, result.stdout + result.stderr);
  }
});
