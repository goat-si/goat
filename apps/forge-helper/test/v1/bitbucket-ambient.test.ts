import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { once } from "node:events";
import { makeProviderRuntime } from "../../src/drivers/runtime.ts";
import { driver } from "../../../../packages/v1/source-control-bitbucket/src/server/driver.ts";
import { settingsWith } from "../support/fakes.ts";

test("Bitbucket real driver refuses ambient environment tokens without an admitted snapshot", async () => {
  const auth: string[] = [];
  const server = createServer((req, res) => { auth.push(String(req.headers.authorization)); res.writeHead(401); res.end(); });
  server.listen(0, "127.0.0.1"); await once(server, "listening");
  const address = server.address(); assert.ok(address && typeof address !== "string");
  process.env.GOAT_BITBUCKET_API_BASE_URL = `http://127.0.0.1:${address.port}/2.0`;
  process.env.GOAT_BITBUCKET_ACCESS_TOKEN = "synthetic-ambient";
  const runtime = makeProviderRuntime({ get: () => settingsWith() });
  try {
    const instance = await runtime.build(driver.make);
    await assert.rejects(runtime.run(instance.pullRequests!.getChangeRequest({ cwd: "/", repository: "acme/web", host: `127.0.0.1:${address.port}`, number: 7 }), { signal: new AbortController().signal }));
    assert.deepEqual(auth, []);
  } finally { await runtime.dispose(); server.close(); delete process.env.GOAT_BITBUCKET_API_BASE_URL; delete process.env.GOAT_BITBUCKET_ACCESS_TOKEN; }
});
