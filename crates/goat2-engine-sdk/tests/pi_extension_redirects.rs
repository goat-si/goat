//! The Pi extension's HTTP MCP client, run by Node from the real embedded source: it sends GOAT's
//! bearer and external servers' key headers, so a redirect must fail instead of moving them.

use std::path::PathBuf;
use std::process::Command;

#[test]
fn http_mcp_client_refuses_redirects_for_goat_and_external_servers() {
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/pi/pi-goat-mcp-extension.ts")
        .canonicalize()
        .expect("pi-goat-mcp-extension.ts exists");
    let script = r#"
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as http from "node:http";
import * as module from "node:module";
import * as os from "node:os";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

const extPath = process.env.EXT_PATH;
const extUrl = pathToFileURL(extPath).href;
const stubs = {
  "stub:///@earendil-works/pi-coding-agent": "export function stripFrontmatter(s) { return s; }",
  "stub:///typebox": "export const Type = { Object: () => ({}), Unsafe: (v) => v };",
};
module.registerHooks({
  resolve(specifier, context, nextResolve) {
    const url = "stub:///" + specifier;
    return url in stubs ? { shortCircuit: true, url } : nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    if (url in stubs) return { shortCircuit: true, format: "module", source: stubs[url] };
    if (url === extUrl) {
      const source =
        fs.readFileSync(extPath, "utf8") +
        "\nexport { createHttpMcpClient, createMcpClient, registerExternalMcpServers };\n";
      return { shortCircuit: true, format: "module-typescript", source };
    }
    return nextLoad(url, context);
  },
});
const { createHttpMcpClient, createMcpClient, registerExternalMcpServers } = await import(extUrl);

const listen = async (handler) => {
  const server = http.createServer(handler);
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { server, url: "http://127.0.0.1:" + server.address().port + "/mcp" };
};
const seen = [];
const target = await listen((req, res) => {
  seen.push(req.method + " " + JSON.stringify(req.headers));
  res.setHeader("content-type", "application/json");
  res.end(JSON.stringify({ jsonrpc: "2.0", id: 1, result: { tools: [] } }));
});
let status = 307;
let redirectNotifications = false;
const origin = await listen((req, res) => {
  let body = "";
  req.on("data", (chunk) => { body += chunk; });
  req.on("end", () => {
    const message = JSON.parse(body);
    if (redirectNotifications && message.id !== undefined) {
      res.setHeader("content-type", "application/json");
      res.end(JSON.stringify({ jsonrpc: "2.0", id: message.id, result: {} }));
      return;
    }
    res.writeHead(status, { location: target.url });
    res.end();
  });
});

const clients = () => [
  ["goat", createMcpClient(origin.url, "goat-secret-5521")],
  ["external", createHttpMcpClient(origin.url, { "x-api-key": "external-secret-8812" })],
];
for (status of [301, 302, 303, 307, 308]) {
  for (const [name, client] of clients()) {
    let error;
    try { await client.connect(); } catch (caught) { error = caught; }
    assert.deepEqual(seen, [], name + " followed a " + status);
    assert.ok(error, name + " " + status + " must fail");
    assert.match(String(error.message), new RegExp("failed \\(" + status + "\\)"));
    assert.doesNotMatch(String(error.message), /secret/);
  }
}
// A notification has no answer to check: it must not follow either.
redirectNotifications = true;
status = 307;
for (const [name, client] of clients()) {
  await client.connect();
  assert.deepEqual(seen, [], name + " followed a redirected notification");
}

// The person learns what to change, without the address the server named.
redirectNotifications = false;
const serversFile = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "goat2-pi-redirect-")), "servers.json");
const noticeFor = async (url) => {
  fs.writeFileSync(serversFile, JSON.stringify([{ providerName: "moved", transport: "http", url, headers: {} }]));
  process.env.GOAT_EXTERNAL_MCP_SERVERS_FILE = serversFile;
  const starts = [];
  await registerExternalMcpServers({
    on: (event, handler) => { if (event === "session_start") starts.push(handler); },
    registerTool: () => assert.fail("no tool from a server that did not answer"),
  });
  const notices = [];
  for (const start of starts) await start({}, { ui: { notify: (text) => notices.push(text) } });
  assert.equal(notices.length, 1);
  return notices[0];
};
try {
  const moved = await noticeFor(origin.url);
  assert.match(moved, /"moved" unavailable/);
  assert.match(moved, /redirect/);
  assert.ok(!moved.includes(target.url));
  const refused = await listen((_req, res) => { res.writeHead(500); res.end("down"); });
  assert.doesNotMatch(await noticeFor(refused.url), /redirect/);
  refused.server.close();
} finally {
  fs.rmSync(path.dirname(serversFile), { recursive: true, force: true });
}
origin.server.close();
target.server.close();
"#;
    let output = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .env("EXT_PATH", &source)
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
