// The desktop updater behind a real proxy: the real Electron, its real network stack and the real updater adapter, against
// a TLS update server that this computer cannot reach by name except through a local HTTP/CONNECT proxy.
// CI installs no Electron binary (ELECTRON_SKIP_BINARY_DOWNLOAD), so there it is skipped; updateProxy.test.ts and
// updateFetch.test.ts cover the same rules without Electron.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash, generateKeyPairSync, sign, X509Certificate } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer as createHttpServer, type IncomingMessage, type ServerResponse } from "node:http";
import { createServer as createTlsServer } from "node:https";
import { createRequire } from "node:module";
import { connect, type AddressInfo, type Server, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, before, describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import { build } from "rolldown";
import { createG2dtPatch } from "../../../../scripts/release/binary-delta.ts";
import { cleanHostTestEnv } from "../test-fixtures/cleanTestEnv.ts";
import type { UpdateProxyPlan, UpdateProxyResult, UpdateProxyScenario } from "../test-fixtures/updateProxyElectron.main.ts";
import { deltaManifestPayload, serializeDeltaManifest, type UnsignedDeltaManifest } from "./deltaManifest.ts";
import { createCanonicalManifestPayload } from "./updateIntegrity.ts";

const here = dirname(fileURLToPath(import.meta.url));

/** The installed Electron, or null. Never downloads one. */
function installedElectron(): string | null {
  const root = dirname(createRequire(import.meta.url).resolve("electron/package.json"));
  if (!existsSync(join(root, "path.txt"))) return null;
  const path = join(root, "dist", readFileSync(join(root, "path.txt"), "utf8"));
  return existsSync(path) ? path : null;
}

function hasOpenssl(): boolean {
  try {
    execFileSync("openssl", ["version"], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
}

const electron = installedElectron();
const skip = electron === null ? "Electron is not installed here" : !hasOpenssl() ? "openssl is not installed here" : false;

const USER = "updater";
const PASSWORD = "canary-pw:@/7";
const CREDENTIALS = `${encodeURIComponent(USER)}:${encodeURIComponent(PASSWORD)}`;
const BASIC = Buffer.from(`${USER}:${PASSWORD}`).toString("base64");

/** Resolves nowhere: only a proxy reaches it. */
const HIDDEN = "https://updates.goat.test";
/** Where the update server sends downloads, like GitHub's release assets. */
const CDN = "https://cdn.goat.test";
/** Electron can also reach this one without a proxy (--host-resolver-rules), so a request that skips the proxy shows. */
const REACHABLE = "https://reachable.goat.test";

const sha256 = (bytes: Uint8Array): string => createHash("sha256").update(bytes).digest("hex");
const { publicKey, privateKey } = generateKeyPairSync("ed25519");
const installer = (version: string): Buffer =>
  Buffer.concat([Buffer.from(`installer ${version}`), ...Array.from({ length: 3000 }, (_, i) => createHash("sha256").update(`block ${i}`).digest())]);
const file = (version: string): string => `GOAT-${version}-linux-x64.tar.gz`;

type Answer = (request: IncomingMessage, response: ServerResponse) => void;
const listen = (server: Server): Promise<number> =>
  new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve((server.address() as AddressInfo).port)));

type ProxyMode = "open" | "sign-in" | "forbidden" | "silent" | "drops";
interface Proxy {
  readonly server: Server;
  readonly url: string;
  readonly address: string;
  /** Every CONNECT: its target and whether it carried the right credentials. */
  readonly connects: { readonly target: string; readonly signedIn: boolean }[];
}

describe("the updater behind a proxy (real Electron)", { skip, timeout: 120_000 }, () => {
  const scratch = mkdtempSync(join(tmpdir(), "goat2-update-proxy-"));
  const servers: Server[] = [];
  const sockets = new Set<Socket>();
  const routes = new Map<string, Answer>();
  const viaProxy: string[] = [];
  const direct: string[] = [];
  const proxies = {} as Record<ProxyMode, Proxy>;
  const results = new Map<string, UpdateProxyResult>();
  let output = "";
  let slowClosed = false;

  const track = (server: Server): Server => {
    servers.push(server);
    server.on("connection", (socket: Socket) => {
      sockets.add(socket);
      socket.on("close", () => sockets.delete(socket));
    });
    return server;
  };

  async function startProxy(mode: ProxyMode, originPort: number): Promise<Proxy> {
    const connects: Proxy["connects"][number][] = [];
    const server = track(createHttpServer((_request, response) => response.writeHead(502).end()));
    server.on("connect", (request: IncomingMessage, client: Socket) => {
      client.on("error", () => undefined);
      const signedIn = request.headers["proxy-authorization"] === `Basic ${BASIC}`;
      if (request.url?.endsWith(".goat.test:443")) connects.push({ target: request.url, signedIn });
      if (mode === "silent") return;
      if (mode === "drops") return void client.destroy();
      if (mode === "forbidden") return void client.end("HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
      if (mode === "sign-in" && !signedIn) {
        return void client.end('HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm="corp"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n');
      }
      const upstream = connect(originPort, "127.0.0.1", () => {
        client.write("HTTP/1.1 200 Connection Established\r\n\r\n");
        upstream.pipe(client);
        client.pipe(upstream);
      });
      upstream.on("error", () => client.destroy());
      client.on("close", () => upstream.destroy());
    });
    const port = await listen(server);
    return { server, url: `http://127.0.0.1:${port}`, address: `127.0.0.1:${port}`, connects };
  }

  const bytes = (body: Uint8Array | string): Answer => (_request, response) => {
    response.writeHead(200, { "content-type": "application/octet-stream", "content-length": Buffer.byteLength(body) });
    response.end(body);
  };
  const redirect = (location: string): Answer => (_request, response) => void response.writeHead(302, { location }).end();

  /** A signed release of `version` on `host`, its files behind a redirect, with a patch from `from`. */
  async function publish(host: string, folder: string, version: string, from: string): Promise<void> {
    const target = installer(version);
    const { patch } = await createG2dtPatch(installer(from), target);
    const at = `/${folder}/${version}`;
    const patchName = `${file(version)}.from-goat2-v${from}.g2dt`;
    const deltas: UnsignedDeltaManifest = {
      schemaVersion: 1, toVersion: `goat2-v${version}`, channel: "stable", platform: "linux-x64", serial: 5, expiresAt: "2999-01-01T00:00:00Z",
      deltas: [{
        fromVersion: `goat2-v${from}`, toVersion: `goat2-v${version}`, baseSha256: sha256(installer(from)), targetSha256: sha256(target),
        patchSha256: sha256(patch), patchSize: patch.length, targetSize: target.length, url: `${host}${at}/${patchName}`,
      }],
    };
    const feed: Record<string, unknown> = {
      version, url: `${host}${at}/${file(version)}`, fileName: file(version), sha256: sha256(target), size: target.length, channel: "latest", serial: 5,
      expiresAt: new Date(Date.now() + 86_400_000).toISOString(), signature: sign(null, target, privateKey).toString("base64"),
    };
    feed["manifestSignature"] = sign(null, createCanonicalManifestPayload(feed), privateKey).toString("base64");
    const deltaPayload = deltaManifestPayload(deltas);
    routes.set(`${host}/${folder}/latest.json`, bytes(JSON.stringify(feed)));
    routes.set(`${host}${at}/${file(version)}`, redirect(`${CDN}${at}/${file(version)}`));
    routes.set(`${CDN}${at}/${file(version)}`, bytes(target));
    routes.set(`${host}${at}/${patchName}`, redirect(`${CDN}${at}/${patchName}`));
    routes.set(`${CDN}${at}/${patchName}`, bytes(patch));
    routes.set(`${host}${at}/delta-manifest-linux-x64.json`, bytes(serializeDeltaManifest({
      ...deltas, ed25519Signature: sign(null, deltaPayload, privateKey).toString("base64"),
    })));
  }

  const result = (name: string): UpdateProxyResult => {
    const found = results.get(name);
    assert.ok(found, `no result for "${name}":\n${output}`);
    return found;
  };
  const proxyProblem = (name: string, code: RegExp): void => {
    const { error, errorName } = result(name);
    assert.match(error ?? "no error", /Could not reach the update server through your proxy/u, name);
    assert.match(error ?? "", code, name);
    assert.equal(errorName, "UpdateProxyError", name);
  };

  before(async () => {
    const [key, cert] = [join(scratch, "key.pem"), join(scratch, "cert.pem")];
    execFileSync("openssl", [
      "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", cert, "-days", "2", "-subj", "/CN=updates.goat.test",
      "-addext", "subjectAltName=DNS:updates.goat.test,DNS:cdn.goat.test,DNS:reachable.goat.test",
    ], { stdio: "ignore" });
    const tls = { key: readFileSync(key), cert: readFileSync(cert) };
    const origin = (seen: string[]): Server => track(createTlsServer(tls, (request, response) => {
      const url = `https://${request.headers.host}${request.url}`;
      seen.push(url);
      const answer = routes.get(url);
      if (answer) answer(request, response);
      else response.writeHead(404).end();
    }));
    const originPort = await listen(origin(viaProxy));
    const directPort = await listen(origin(direct));
    for (const mode of ["open", "sign-in", "forbidden", "silent", "drops"] as const) proxies[mode] = await startProxy(mode, originPort);

    await publish(HIDDEN, "first", "1.1.0", "1.0.0");
    await publish(HIDDEN, "second", "1.2.0", "1.1.0");
    await publish(REACHABLE, "first", "1.1.0", "1.0.0");
    routes.set(`${HIDDEN}/plain/latest.json`, redirect("http://updates.goat.test/first/latest.json"));
    routes.set(`${HIDDEN}/loop/latest.json`, redirect(`${HIDDEN}/loop/latest.json`));
    routes.set(`${HIDDEN}/slow`, (request, response) => {
      request.socket.on("close", () => { slowClosed = !output.includes('"name":"silent"'); });
      response.writeHead(200, { "content-type": "application/octet-stream", "content-length": 1_000_000 });
      response.write(Buffer.alloc(16_384));
    });

    const signedIn = proxies["sign-in"].url.replace("http://", `http://${CREDENTIALS}@`);
    const cache = (name: string): string => join(scratch, "cache", name);
    const check = (name: string, env: Record<string, string>, feed = `${REACHABLE}/first`): UpdateProxyScenario =>
      ({ name, env, feed, currentVersion: "1.0.0", cacheDir: cache(name), checkOnly: true });
    const scenarios: UpdateProxyScenario[] = [
      // The first request of a run is the one most likely to leave before its proxy is in place.
      { name: "full", env: { HTTPS_PROXY: signedIn }, feed: `${HIDDEN}/first`, currentVersion: "1.0.0", cacheDir: cache("signed-in") },
      { name: "delta", env: { HTTPS_PROXY: signedIn }, feed: `${HIDDEN}/second`, currentVersion: "1.1.0", cacheDir: cache("signed-in") },
      ...Array.from({ length: 10 }, (_, i) => check(`no leak ${i}`, { HTTPS_PROXY: proxies.open.url })),
      check("no proxy", {}, `${HIDDEN}/first`),
      check("lowercase", { https_proxy: proxies.open.url }, `${HIDDEN}/first`),
      check("mixed case", { Https_Proxy: proxies.open.url }, `${HIDDEN}/first`),
      check("ALL_PROXY", { ALL_PROXY: proxies.open.url }, `${HIDDEN}/first`),
      { ...check("NO_PROXY", { HTTPS_PROXY: proxies.forbidden.url, NO_PROXY: "other.test,.goat.test" }) },
      check("forbidden", { HTTPS_PROXY: proxies.forbidden.url }),
      check("drops", { HTTPS_PROXY: proxies.drops.url }),
      // Before "silent", so the connection has to close while Electron still runs.
      { ...check("cancel", { HTTPS_PROXY: proxies.open.url }), cancel: `${HIDDEN}/slow` },
      { ...check("silent", { HTTPS_PROXY: proxies.silent.url }), timeoutMs: 1_500 },
      check("not running", { HTTPS_PROXY: "http://127.0.0.1:1" }),
      check("no credentials", { HTTPS_PROXY: proxies["sign-in"].url }),
      check("wrong credentials", { HTTPS_PROXY: proxies["sign-in"].url.replace("http://", "http://updater:canary-wrong@") }),
      check("unusable value", { HTTPS_PROXY: `ftp://${CREDENTIALS}@proxy.goat.test` }),
      check("redirect to http", { HTTPS_PROXY: proxies.open.url }, `${HIDDEN}/plain`),
      check("redirect loop", { HTTPS_PROXY: proxies.open.url }, `${HIDDEN}/loop`),
    ];
    const fingerprint = `sha256/${createHash("sha256").update(new X509Certificate(tls.cert).raw).digest("base64")}`;
    const plan: UpdateProxyPlan = {
      certificateFingerprint: fingerprint, publicKeyPem: publicKey.export({ type: "spki", format: "pem" }).toString(), scenarios,
    };
    writeFileSync(join(scratch, "package.json"), JSON.stringify({ name: "goat2-update-proxy-test", main: "main.mjs", type: "module" }));
    await build({
      input: join(here, "..", "test-fixtures", "updateProxyElectron.main.ts"),
      platform: "node",
      external: [/^electron$/u, /^node:/u],
      logLevel: "warn",
      output: { file: join(scratch, "main.mjs"), format: "esm", codeSplitting: false },
    });

    const electronArgs = [`--host-resolver-rules=MAP reachable.goat.test:443 127.0.0.1:${directPort}`, scratch];
    await launch(plan, electronArgs, {});
    if (process.platform === "linux") {
      await launch({ ...plan, scenarios: [
        check("system proxy", {}, `${HIDDEN}/first`),
        check("system proxy, NO_PROXY", { NO_PROXY: "reachable.goat.test" }),
        check("system proxy, environment first", { HTTPS_PROXY: proxies.forbidden.url }, `${HIDDEN}/first`),
      ] }, electronArgs, { https_proxy: proxies.open.url });
      await launch({ ...plan, scenarios: [check("system proxy forbids", {})] }, electronArgs, { https_proxy: proxies.forbidden.url });
    }
  });

  /**
   * Runs the plan in one Electron process. On Linux without a desktop session Chromium's system proxy settings are the proxy
   * variables that process starts with, so it gets only `systemProxy` and none of the computer that runs the test.
   */
  async function launch(plan: UpdateProxyPlan, args: readonly string[], systemProxy: Record<string, string>): Promise<void> {
    writeFileSync(join(scratch, "plan.json"), JSON.stringify(plan));
    const cleared = Object.fromEntries(
      Object.keys(process.env)
        .filter((name) => /_proxy$/iu.test(name) || ["DISPLAY", "WAYLAND_DISPLAY", "XDG_CURRENT_DESKTOP", "DESKTOP_SESSION", "GNOME_DESKTOP_SESSION_ID", "KDE_FULL_SESSION"].includes(name))
        .map((name) => [name, undefined]),
    );
    const child = spawn(electron!, [
      ...(process.platform === "linux" ? ["--no-sandbox", "--ozone-platform=headless"] : []),
      `--user-data-dir=${join(scratch, "user-data")}`,
      ...args,
    ], { env: cleanHostTestEnv({ ...cleared, ...systemProxy, UPDATE_PROXY_PLAN: join(scratch, "plan.json") }), stdio: ["ignore", "pipe", "pipe"] });
    let printed = "";
    child.stdout.on("data", (chunk: Buffer) => { printed += chunk.toString(); output += chunk.toString(); });
    child.stderr.on("data", (chunk: Buffer) => { output += chunk.toString(); });
    const kill = setTimeout(() => child.kill("SIGKILL"), 60_000);
    await new Promise((resolve) => child.on("close", resolve));
    clearTimeout(kill);
    for (const line of printed.split("\n")) {
      if (!line.startsWith("UPDATE_PROXY_RESULT ")) continue;
      const parsed = JSON.parse(line.slice("UPDATE_PROXY_RESULT ".length)) as UpdateProxyResult;
      results.set(parsed.name, parsed);
    }
  }

  after(() => {
    for (const socket of sockets) socket.destroy();
    for (const server of servers) server.close();
    rmSync(scratch, { recursive: true, force: true });
  });

  it("downloads and verifies a full update through a proxy that asks for a sign-in", () => {
    const { file: path, error } = result("full");
    assert.equal(error, null);
    assert.deepEqual(readFileSync(path!), installer("1.1.0"));
    for (const url of [`${HIDDEN}/first/latest.json`, `${HIDDEN}/first/1.1.0/delta-manifest-linux-x64.json`, `${CDN}/first/1.1.0/${file("1.1.0")}`]) {
      assert.ok(viaProxy.includes(url), url);
    }
  });

  it("downloads the next update as a patch through the same proxy", () => {
    const { file: path, error } = result("delta");
    assert.equal(error, null);
    assert.deepEqual(readFileSync(path!), installer("1.2.0"));
    assert.ok(viaProxy.includes(`${CDN}/second/1.2.0/${file("1.2.0")}.from-goat2-v1.1.0.g2dt`));
    assert.ok(!viaProxy.includes(`${CDN}/second/1.2.0/${file("1.2.0")}`), "the full installer was downloaded too");
  });

  it("cannot reach the update server without the proxy, and does not blame one", () => {
    assert.match(result("no proxy").error ?? "no error", /ERR_NAME_NOT_RESOLVED/u);
    assert.doesNotMatch(result("no proxy").error ?? "", /proxy/iu);
  });

  it("reads the proxy variables in any case, and ALL_PROXY", () => {
    for (const name of ["lowercase", "mixed case", "ALL_PROXY"]) assert.equal(result(name).error, null, name);
  });

  it("uses the system's proxy when the environment names none", { skip: process.platform === "linux" ? false : "only Linux takes it from a variable" }, () => {
    assert.equal(result("system proxy").error, null);
    assert.equal(result("system proxy, NO_PROXY").error, null);
    proxyProblem("system proxy, environment first", /ERR_TUNNEL_CONNECTION_FAILED/u);
    proxyProblem("system proxy forbids", /ERR_TUNNEL_CONNECTION_FAILED/u);
    assert.match(result("system proxy forbids").error ?? "", /Check your proxy settings/u);
  });

  it("goes direct for a NO_PROXY host, and only for one", () => {
    const names = ["NO_PROXY", ...(process.platform === "linux" ? ["system proxy, NO_PROXY"] : [])];
    for (const name of names) assert.equal(result(name).error, null, name);
    assert.deepEqual(direct, names.map(() => `${REACHABLE}/first/latest.json`), "exactly the NO_PROXY checks reached the server directly");
  });

  it("says that the proxy is the problem, and never goes around it", () => {
    proxyProblem("forbidden", /ERR_TUNNEL_CONNECTION_FAILED/u);
    assert.match(result("forbidden").error ?? "", /Correct HTTPS_PROXY/u);
    proxyProblem("drops", /ERR_EMPTY_RESPONSE/u);
    proxyProblem("silent", /ERR_TIMED_OUT/u);
    proxyProblem("not running", /ERR_PROXY_CONNECTION_FAILED/u);
    proxyProblem("no credentials", /ERR_PROXY_AUTH_REQUESTED/u);
    proxyProblem("wrong credentials", /ERR_PROXY_AUTH_REQUESTED/u);
    proxyProblem("unusable value", /ERR_NO_SUPPORTED_PROXIES/u);
    for (let i = 0; i < 10; i += 1) assert.equal(result(`no leak ${i}`).error, null);
  });

  it("keeps the redirect rules", () => {
    assert.match(result("redirect to http").error ?? "no error", /https/iu);
    assert.notEqual(result("redirect to http").errorName, "UpdateProxyError");
    assert.match(result("redirect loop").error ?? "no error", /redirect/iu);
    assert.equal(viaProxy.filter((url) => url === `${HIDDEN}/loop/latest.json`).length, 4, "the first request and 3 redirects");
  });

  it("closes the connection of a download it cancels", () => {
    assert.equal(result("cancel").error, null);
    assert.equal(slowClosed, true, "the connection stayed open until Electron exited");
  });

  it("asks a proxy for nothing but the update, and signs in once per request", () => {
    assert.ok(proxies["sign-in"].connects.some((entry) => entry.signedIn));
    assert.ok(proxies.open.connects.every((entry) => !entry.signedIn));
    assert.doesNotMatch(output, /gvt1|dictionary/iu);
  });

  it("never prints the proxy's credentials", () => {
    const everything = output + JSON.stringify([...results.values()]);
    for (const secret of [PASSWORD, encodeURIComponent(PASSWORD), "canary-", BASIC, "Proxy-Authorization"]) {
      assert.ok(!everything.toLowerCase().includes(secret.toLowerCase()), "a proxy credential was printed");
    }
  });
});
