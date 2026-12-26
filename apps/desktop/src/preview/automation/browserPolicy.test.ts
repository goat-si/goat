// Track 6A-2 security tests: the person's agent browser policy in the Electron agent egress guard (red first: without
// the policy check in egressGuard.ts these fail).
import { strict as assert } from "node:assert";
import { afterEach, test } from "node:test";
import {
  agentBrowserPolicy,
  installAgentBrowserPolicy,
  isBlockedBrowserUrl,
  isLoopbackOrigin,
  parseAgentBrowserPolicy,
  resetAgentBrowserPolicyFloor,
} from "./browserPolicy.ts";
import { checkAgentEgressUrl, checkAgentPopupOpenUrl, evaluateAgentWebRequest } from "./egressGuard.ts";

const publicLookup = async () => [{ address: "93.184.216.34", family: 4 }];
let generation = 0;
const install = (agentAccess: boolean, blockedBrowserHosts: string[]) =>
  installAgentBrowserPolicy({ generation: ++generation, agentAccess, blockedBrowserHosts, captureRedaction: "all" });

afterEach(() => {
  install(true, []);
});

test("a blocked host and its subdomains are refused for navigation, redirects, subresources, WebSockets and popups", async () => {
  assert.equal(checkAgentEgressUrl("https://example.com/").allowed, true);
  install(true, ["example.com"]);
  for (const url of ["https://example.com/", "https://WWW.example.com.:8443/a", "http://deep.api.example.com/x"]) {
    assert.equal(checkAgentEgressUrl(url).allowed, false, url);
  }
  assert.equal(checkAgentEgressUrl("https://notexample.com/").allowed, true);
  assert.equal(checkAgentEgressUrl("https://example.com.evil.net/").allowed, true);
  const policy = { allowedLoopbackOrigin: null, currentUrl: "https://other.org/", lookup: publicLookup };
  for (const details of [
    { url: "https://cdn.example.com/a.js", resourceType: "script" },
    { url: "wss://live.example.com/socket", resourceType: "webSocket" },
    { url: "https://sub.example.com/frame", resourceType: "subFrame" },
  ]) {
    assert.equal((await evaluateAgentWebRequest(details, policy)).allowed, false, details.url);
  }
  const redirect = await evaluateAgentWebRequest(
    { url: "https://example.com/landing", resourceType: "mainFrame" },
    { ...policy, prevHopUrl: "https://other.org/go" },
  );
  assert.equal(redirect.allowed, false);
  assert.equal(checkAgentPopupOpenUrl("https://login.example.com/").allowed, false);
  assert.equal((await evaluateAgentWebRequest({ url: "https://other.org/a.png", resourceType: "image" }, policy)).allowed, true);
});

test("agent browser access off refuses every agent request, even to unlisted hosts", async () => {
  install(false, []);
  assert.equal(checkAgentEgressUrl("https://other.org/").allowed, false);
  const verdict = await evaluateAgentWebRequest(
    { url: "https://other.org/a.png", resourceType: "image" },
    { allowedLoopbackOrigin: null, currentUrl: "https://other.org/", lookup: publicLookup },
  );
  assert.equal(verdict.allowed, false);
});

test("IP literals match exactly and blob: URLs are judged by their origin", () => {
  assert.equal(isBlockedBrowserUrl("http://10.0.0.5:3000/", ["10.0.0.5"]), true);
  assert.equal(isBlockedBrowserUrl("http://10.0.0.50/", ["10.0.0.5"]), false);
  assert.equal(isBlockedBrowserUrl("http://[::1]:5173/", ["[::1]"]), true);
  assert.equal(isBlockedBrowserUrl("blob:https://app.example.com/0b7e", ["example.com"]), true);
  assert.equal(isBlockedBrowserUrl("data:text/html,hi", ["example.com"]), false);
});

test("a port of GOAT itself is refused on every host name, also for a redirect, a popup and a WebSocket", async () => {
  const policy = parseAgentBrowserPolicy({ generation: ++generation, agentAccess: true, blockedBrowserHosts: [":4773", ":80"] });
  assert.ok(policy && installAgentBrowserPolicy(policy));
  for (const url of [
    "http://127.0.0.1:4773/",
    "http://localhost:4773/x",
    "http://[::1]:4773/",
    "http://rebound.example:4773/",
    "blob:http://localhost:4773/0b7e",
    "http://example.org/",
    "ws://example.org/",
  ]) {
    assert.equal(isBlockedBrowserUrl(url, policy.blockedBrowserHosts), true, url);
  }
  for (const url of ["http://localhost:47730/", "https://example.org/", "about:blank", "http://4773.example:81/"]) {
    assert.equal(isBlockedBrowserUrl(url, policy.blockedBrowserHosts), false, url);
  }
  const from = { allowedLoopbackOrigin: "http://localhost:3000", currentUrl: "http://localhost:3000/", lookup: publicLookup };
  for (const [url, resourceType] of [["http://localhost:4773/", "mainFrame"], ["ws://localhost:4773/ws", "webSocket"]] as const) {
    const verdict = await evaluateAgentWebRequest({ url, resourceType }, { ...from, prevHopUrl: "http://localhost:3000/go" });
    assert.match(JSON.stringify(verdict), /belongs to GOAT/u, url);
  }
  assert.match(JSON.stringify(checkAgentPopupOpenUrl("http://localhost:4773/")), /belongs to GOAT/u);
});

test("a malformed or older policy never replaces the installed one; the floor resets per attach", () => {
  install(true, ["example.com"]);
  const installed = agentBrowserPolicy();
  for (const bad of [
    undefined,
    null,
    { generation: 99, agentAccess: true },
    { generation: 99, agentAccess: true, blockedBrowserHosts: ["https://x.org"] },
    { generation: 99, agentAccess: true, blockedBrowserHosts: ["Upper.COM"] },
    { generation: 99, agentAccess: true, blockedBrowserHosts: [":65536"] },
    { generation: 99, agentAccess: true, blockedBrowserHosts: [":0"] },
    { generation: -1, agentAccess: true, blockedBrowserHosts: [] },
    { generation: 99, agentAccess: true, blockedBrowserHosts: [], extra: true },
  ]) {
    assert.equal(parseAgentBrowserPolicy(bad), null, JSON.stringify(bad));
  }
  assert.equal(installAgentBrowserPolicy({ generation: installed.generation - 1, agentAccess: true, blockedBrowserHosts: [], captureRedaction: "all" }), false);
  assert.deepEqual(agentBrowserPolicy(), installed);
  resetAgentBrowserPolicyFloor();
  assert.equal(installAgentBrowserPolicy({ generation: 0, agentAccess: true, blockedBrowserHosts: [], captureRedaction: "all" }), true);
  generation = 0;
});

test("the capture setting is read from the policy: absent screens every site, an unknown value voids the policy", () => {
  const policy = { generation: 1, agentAccess: true, blockedBrowserHosts: [] };
  assert.equal(parseAgentBrowserPolicy(policy)?.captureRedaction, "all", "a host from before the setting");
  for (const mode of ["all", "skip-localhost", "off"]) {
    assert.equal(parseAgentBrowserPolicy({ ...policy, captureRedaction: mode })?.captureRedaction, mode);
  }
  for (const mode of ["none", "", null, false]) {
    assert.equal(parseAgentBrowserPolicy({ ...policy, captureRedaction: mode }), null, String(mode));
  }
});

test("only a parsed loopback host counts as local", () => {
  for (const origin of ["http://localhost:3000", "https://LOCALHOST/a", "http://127.0.0.1:5173/", "http://[::1]:8080", "http://app.localhost:3000/"]) {
    assert.equal(isLoopbackOrigin(origin), true, origin);
  }
  for (const origin of [
    "https://localhost.evil.com", "https://127.0.0.1.evil.com", "https://example.com/?u=http://localhost", "https://localhost@evil.com/",
    "https://evil-localhost/", "http://127.0.0.2/", "http://0.0.0.0/", "http://192.168.0.10/", "file:///localhost", "null", "localhost", "",
  ]) {
    assert.equal(isLoopbackOrigin(origin), false, origin);
  }
});
