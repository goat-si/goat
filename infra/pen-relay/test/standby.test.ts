// The standby gate in the real runtime: KV, the cron handler, static assets and live sockets.
import * as NodeFS from "node:fs";
import * as NodeHttp from "node:http";
import type * as NodeNet from "node:net";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vite-plus/test";
import { nodeIdFromSignPub } from "../src/identity.ts";
import { CloseCode, FrameType } from "@goat2/pen-protocol/wire";
import { client, fakeNode, randomSeed, type Relay, startRelay } from "./harness.ts";

const CONFIG = NodePath.join(import.meta.dirname, "standby.wrangler.jsonc");

async function startPrimary(status: number) {
  const server = NodeHttp.createServer((_request, response) => {
    response.statusCode = status;
    response.end();
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as NodeNet.AddressInfo;
  return {
    url: `http://127.0.0.1:${port}/healthz`,
    stop: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}

async function tick(relay: Relay) {
  const response = await fetch(`${relay.url}/cdn-cgi/handler/scheduled`);
  expect(await response.text()).toBe("ok");
}

function upgradeStatus(relay: Relay, path: string): Promise<{ status: number; body: string }> {
  return new Promise((resolve, reject) => {
    const request = NodeHttp.request(relay.url + path, {
      headers: {
        connection: "Upgrade",
        upgrade: "websocket",
        "sec-websocket-version": "13",
        "sec-websocket-key": Buffer.from(crypto.getRandomValues(new Uint8Array(16))).toString("base64"),
      },
    });
    request.once("upgrade", (_response, socket) => {
      socket.destroy();
      resolve({ status: 101, body: "" });
    });
    request.once("response", (response) => {
      let body = "";
      response.setEncoding("utf8").on("data", (chunk: string) => (body += chunk));
      response.once("end", () => resolve({ status: response.statusCode ?? 0, body }));
    });
    request.once("error", reject);
    request.end();
  });
}

/** Storage files of Rooms: each writes one as soon as it is called. The runtime itself makes metadata.sqlite. */
function roomFiles(relay: Relay): Array<string> {
  return NodeFS.readdirSync(relay.persist, { recursive: true, encoding: "utf8" }).filter(
    (file) =>
      /(^|\/)do\//.test(file) &&
      file.endsWith(".sqlite") &&
      NodePath.basename(file) !== "metadata.sqlite",
  );
}

describe("standby Worker while the primary is healthy", () => {
  const assets = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "pen-relay-assets-"));
  let primary: Awaited<ReturnType<typeof startPrimary>>;
  let relay: Relay;
  beforeAll(async () => {
    for (const name of ["install.sh", "install.ps1"]) {
      NodeFS.writeFileSync(NodePath.join(assets, name), `test ${name}`);
    }
    primary = await startPrimary(200);
    relay = await startRelay(
      { STANDBY_GATE_ENABLED: "true", PRIMARY_HEALTHZ_URL: primary.url },
      { config: CONFIG, assets },
    );
    await tick(relay);
  });
  afterAll(async () => {
    await relay?.stop();
    await primary?.stop();
    NodeFS.rmSync(assets, { recursive: true, force: true });
  });

  it("answers upgrades 503 without creating a Room, and still serves the installers and /healthz", async () => {
    const nodeId = await nodeIdFromSignPub(randomSeed());
    for (const path of ["/v1/node/", "/v1/client/", "/v2/tunnel/"]) {
      const refused = await upgradeStatus(relay, path + nodeId);
      expect(refused.status, path).toBe(503);
      expect(JSON.parse(refused.body)).toEqual({ error: "standby_inactive", reason: "primary_healthy" });
    }
    expect(roomFiles(relay)).toEqual([]);
    for (const name of ["install.sh", "install.ps1"]) {
      expect(await (await fetch(`${relay.url}/${name}`)).text()).toBe(`test ${name}`);
    }
    expect(await (await fetch(`${relay.url}/healthz`)).json()).toMatchObject({ ok: true });
  });
});

describe("standby Worker during an outage", () => {
  let primary: Awaited<ReturnType<typeof startPrimary>>;
  let relay: Relay;
  beforeAll(async () => {
    primary = await startPrimary(503);
    relay = await startRelay(
      {
        STANDBY_GATE_ENABLED: "true",
        PRIMARY_HEALTHZ_URL: primary.url,
        STANDBY_MONTHLY_GB_S_CAP: "3840",
        IDLE_TIMEOUT_MS: "1000",
      },
      { config: CONFIG },
    );
    await tick(relay);
    await tick(relay);
  });
  afterAll(async () => {
    await relay?.stop();
    await primary?.stop();
  });

  it("relays after two failed probes, refuses /v2 with 404, and closes open sockets 1013 when the budget trips", async () => {
    const node = await fakeNode(relay.url, randomSeed());
    await node.ready();
    expect(roomFiles(relay).length).toBeGreaterThan(0);
    expect((await upgradeStatus(relay, `/v2/tunnel/${node.nodeId}`)).status).toBe(404);
    expect(await client(relay.url, await nodeIdFromSignPub(randomSeed())).closed).toBe(CloseCode.Offline);

    const c = client(relay.url, node.nodeId);
    const { sid } = await node.expect(FrameType.Open);
    node.send(FrameType.Data, sid, new TextEncoder().encode("hi"));
    expect(new TextDecoder().decode(await c.messages.next())).toBe("hi");

    // Both keep pinging, so only the budget can end them.
    const keepAlive = async (peer: { sendNow(data: string): void; texts: { next(): Promise<string> } }) => {
      for (;;) {
        peer.sendNow("ping");
        await peer.texts.next();
      }
    };
    void keepAlive(node);
    void keepAlive(c);
    await tick(relay);
    expect(await Promise.all([node.closed, c.closed])).toEqual([1013, 1013]);
  });
});
