import { randomBytes } from "node:crypto";
import { spawn, execFile } from "node:child_process";
import { promisify } from "node:util";
import { isAbsolute } from "node:path";
import { createCliJobStore } from "../jobs.mjs";
import { canonicalJson } from "../../../packages/core/dist/adapters/kkori/codec.js";

const exec = promisify(execFile);
const literal = value => `'${String(value).replaceAll("'", "''")}'`;
const json = value => `${literal(canonicalJson(value))}::jsonb`;

/** Explicit opt-in only. Creates/drops its own random schema inside a disposable
 * loopback kkori_test DB; never truncates shared tables or calls a remote DB. */
export async function postgresJobStore(t) {
  const url = new URL(process.env.KKORI_TEST_DATABASE_URL);
  const executable = process.env.KKORI_SERVER_BIN;
  if (!["postgres:", "postgresql:"].includes(url.protocol)
    || !["127.0.0.1", "localhost", "[::1]"].includes(url.hostname)
    || url.pathname !== "/kkori_test" || !["postgres", "dambi"].includes(url.username)
    || !executable || !isAbsolute(executable)) {
    throw new Error("Database integration requires an absolute KKORI_SERVER_BIN and a loopback disposable kkori_test database");
  }
  const container = process.env.KKORI_TEST_PSQL_CONTAINER;
  if (container && !/^[a-zA-Z0-9][a-zA-Z0-9_.-]{0,127}$/.test(container)) throw new Error("Invalid test psql container");
  const schema = `kkori_eas_it_${randomBytes(8).toString("hex")}`;
  const psqlEnv = { ...process.env, PGHOST: url.hostname, PGPORT: url.port || "5432", PGDATABASE: "kkori_test",
    PGUSER: decodeURIComponent(url.username), PGPASSWORD: decodeURIComponent(url.password), PGCONNECT_TIMEOUT: "5" };
  async function sql(input) {
    const args = ["-X", "-v", "ON_ERROR_STOP=1", "-At", "-U", url.username, "-d", "kkori_test"];
    const child = spawn(container ? "docker" : "psql", container ? ["exec", "-i", container, "psql", ...args] : args,
      { env: psqlEnv, stdio: ["pipe", "pipe", "pipe"] });
    let length = 0;
    child.stdout.on("data", value => { length += value.length; if (length > 1_048_576) child.kill(); });
    child.stderr.on("data", () => {});
    const completed = new Promise((resolve, reject) => {
      child.on("error", () => reject(new Error("Test SQL needs psql on PATH or KKORI_TEST_PSQL_CONTAINER")));
      child.on("close", code => code === 0 ? resolve() : reject(new Error("Isolated test SQL failed")));
    });
    const timeout = setTimeout(() => child.kill(), 15_000);
    child.stdin.on("error", () => {}); child.stdin.end(input);
    try { await completed; } finally { clearTimeout(timeout); }
  }
  await sql(`CREATE SCHEMA ${schema};`);
  t.after(() => sql(`DROP SCHEMA IF EXISTS ${schema} CASCADE;`));
  const scoped = new URL(url); scoped.searchParams.set("options", `-csearch_path=${schema}`);
  const env = { ...process.env, KKORI_DATABASE_URL: scoped.href };
  try { await exec(executable, ["migrate"], { env, timeout: 30_000, maxBuffer: 1_048_576 }); }
  catch { throw new Error("Test server migration failed"); }
  const store = createCliJobStore({ executable, env });
  return {
    ...store,
    // Only immutable analysis output is seeded. Every lifecycle state mutation
    // after this prepared row goes through the real CLI and Rust CAS store.
    async seed(job, { rawScope, observed, evidence }) {
      const body = Buffer.from(canonicalJson(evidence), "utf8");
      await sql(`SET search_path TO ${schema}; BEGIN;
        INSERT INTO kkori_scopes(scope_hash,chain_id,token,scope_json,next_sequence)
          VALUES(${literal(job.scope_hash)},91342,${literal(rawScope.token)},${json(rawScope)},${BigInt(job.sequence) + 1n})
          ON CONFLICT(scope_hash) DO UPDATE SET next_sequence=EXCLUDED.next_sequence;
        INSERT INTO kkori_blocks(chain_id,number,hash,parent_hash,timestamp_ms,finality)
          VALUES(91342,${BigInt(observed.number)},${literal(observed.hash)},${literal(observed.parentHash)},${BigInt(observed.timestamp) * 1000n},'finalized')
          ON CONFLICT(chain_id,number) DO NOTHING;
        INSERT INTO kkori_artifacts(hash,kind,body,bytes)
          VALUES(${literal(job.id)},'evidence',decode('${body.toString("hex")}','hex'),${body.length});
        INSERT INTO kkori_jobs(id,analysis_key,scope_hash,chain_id,observed_block,sequence,evidence_hash,certificate_json,status)
          VALUES(${literal(job.id)},${literal(job.analysis_key)},${literal(job.scope_hash)},91342,${BigInt(observed.number)},${BigInt(job.sequence)},${literal(job.id)},${json(job.certificate_json)},'prepared');
        COMMIT;`);
    },
  };
}
