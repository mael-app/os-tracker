// Runs the worker's handler against a local D1 database built from the real
// migrations, so a value the code accepts but the schema rejects fails here.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { after, before, beforeEach, test } from "node:test";
import { getPlatformProxy } from "wrangler";
import worker from "../src/index.ts";

let platform;
let env;

before(async () => {
  platform = await getPlatformProxy({
    configPath: new URL("../wrangler.toml", import.meta.url).pathname,
    persist: false,
    remoteBindings: false,
  });
  env = { DB: platform.env.DB, AUTH_TOKEN: "secret" };

  const dir = new URL("../migrations/", import.meta.url);
  for (const file of readdirSync(dir).sort()) {
    const statements = readFileSync(new URL(file, dir), "utf8")
      .replace(/^--.*$/gm, "")
      .split(";")
      .filter((sql) => sql.trim());
    await env.DB.batch(statements.map((sql) => env.DB.prepare(sql)));
  }
});

after(() => platform?.dispose());

beforeEach(() => env.DB.prepare("DELETE FROM machines").run());

const call = (path, init) => worker.fetch(new Request(`https://worker.test${path}`, init), env);

const heartbeat = (body, token = "secret") =>
  call("/heartbeat", {
    method: "POST",
    headers: { Authorization: `Bearer ${token}` },
    body,
  });

const status = async () => (await call("/status")).json();

test("rejects a heartbeat without the right token", async () => {
  assert.equal((await heartbeat('{"os":"linux"}', "wrong")).status, 401);
  assert.equal((await call("/heartbeat", { method: "POST" })).status, 401);
  assert.deepEqual(await status(), { online: false, machines: [] });
});

test("rejects an invalid payload", async () => {
  for (const body of ["not json", "{}", '{"os":"beos"}']) {
    assert.equal((await heartbeat(body)).status, 400, body);
  }
});

for (const os of ["macos", "linux", "nixos", "windows"]) {
  test(`stores a heartbeat from ${os}`, async () => {
    assert.equal((await heartbeat(JSON.stringify({ os }))).status, 200);
    assert.equal((await heartbeat(JSON.stringify({ os }))).status, 200);

    const { online, machines } = await status();
    assert.equal(online, true);
    assert.equal(machines.length, 1);
    assert.equal(machines[0].os, os);
    assert.ok(Math.abs(Date.now() - machines[0].last_seen) < 10_000);
  });
}

test("reports a machine offline once its heartbeat is too old", async () => {
  const old = Math.floor(Date.now() / 1000) - 600;
  await env.DB.prepare("INSERT INTO machines (os, last_seen) VALUES ('linux', ?)").bind(old).run();
  assert.deepEqual(await status(), {
    online: false,
    machines: [{ os: "linux", online: false, last_seen: old * 1000 }],
  });
});

test("answers CORS preflights and unknown routes", async () => {
  const preflight = await call("/status", { method: "OPTIONS" });
  assert.equal(preflight.status, 204);
  assert.equal(preflight.headers.get("Access-Control-Allow-Origin"), "*");
  assert.equal((await call("/nope")).status, 404);
  assert.equal((await call("/heartbeat")).status, 404);
});
