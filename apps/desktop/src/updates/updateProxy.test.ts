import assert from "node:assert/strict";
import { test } from "node:test";
import { parseProxyServer, resolveUpdateProxyRoute, UpdateProxyError, type UpdateProxyEnv } from "./updateProxy.ts";
import { describeUpdateErrorCause } from "./updateFailures.ts";

/** The route in one word, or the proxy's rules. */
function route(url: string, env: UpdateProxyEnv): string {
  const answer = resolveUpdateProxyRoute(new URL(url), env);
  return answer.kind === "proxy" ? answer.server.rules : answer.kind;
}
const FEED = "https://updates.example.com/latest.json";

test("without proxy variables the operating system decides", () => {
  assert.equal(route(FEED, {}), "system");
  assert.equal(route(FEED, { HTTPS_PROXY: "  ", NO_PROXY: "other.com" }), "system");
  assert.equal(route(FEED, { HTTP_PROXY: "http://plain:1" }), "system", "HTTP_PROXY is not for https");
});

test("the variable of the scheme wins over ALL_PROXY, lowercase over uppercase, and any case counts", () => {
  assert.equal(route(FEED, { HTTPS_PROXY: "http://a:1", ALL_PROXY: "http://b:2" }), "http://a:1");
  assert.equal(route(FEED, { HTTP_PROXY: "http://a:1", all_proxy: "http://b:2" }), "http://b:2");
  assert.equal(route("http://updates.example.com/", { HTTP_PROXY: "http://a:1", HTTPS_PROXY: "http://b:2" }), "http://a:1");
  assert.equal(route(FEED, { HTTPS_PROXY: "http://upper:1", https_proxy: "http://lower:2" }), "http://lower:2");
  assert.equal(route(FEED, { HTTPS_PROXY: "http://upper:1", https_proxy: "" }), "http://upper:1");
  assert.equal(route(FEED, { Https_Proxy: "http://mixed:3" }), "http://mixed:3");
});

test("proxy values: schemes, default ports, IPv6 and credentials", () => {
  const cases: Record<string, readonly [rules: string, resolved: string]> = {
    "proxy.corp:8080": ["http://proxy.corp:8080", "PROXY proxy.corp:8080"],
    "http://Proxy.Corp/": ["http://proxy.corp:80", "PROXY proxy.corp:80"],
    "https://proxy.corp": ["https://proxy.corp:443", "HTTPS proxy.corp:443"],
    "https://proxy.corp:80": ["https://proxy.corp:80", "HTTPS proxy.corp:80"],
    "socks5h://proxy.corp": ["socks5://proxy.corp:1080", "SOCKS5 proxy.corp:1080"],
    "socks4://proxy.corp:80": ["socks4://proxy.corp:80", "SOCKS proxy.corp:80"],
    "http://[::1]:3128": ["http://[::1]:3128", "PROXY [::1]:3128"],
  };
  for (const [value, [rules, resolved]] of Object.entries(cases)) {
    const server = parseProxyServer(value);
    assert.deepEqual([server?.rules, server?.resolved, server?.credentials], [rules, resolved, null], value);
  }
  const server = parseProxyServer("http://user%40corp:p%3Aw%2F1@proxy.corp:8080");
  assert.deepEqual(server?.credentials, { username: "user@corp", password: "p:w/1" });
  assert.equal(server?.rules, "http://proxy.corp:8080");
  for (const [written, password] of [["100%", "100%"], ["a%^b", "a%^b"], ["a%b%40c", "a%b@c"], ["%zz%25", "%zz%"], ["%ff", "%ff"]] as const) {
    assert.equal(parseProxyServer(`http://u:${written}@proxy.corp`)?.credentials?.password, password, written);
  }
});

test("a value that names no proxy never becomes a direct request", () => {
  for (const value of ["ftp://proxy.corp", "http://", "http://proxy.corp:99999", "http://user:p#w@proxy.corp:1", "constructor://proxy.corp"]) {
    assert.equal(route(FEED, { HTTPS_PROXY: value }), "unusable", value);
  }
});

test("NO_PROXY and this computer go direct", () => {
  const bypassed = (url: string, noProxy: string) => route(url, { HTTPS_PROXY: "http://a:1", no_proxy: noProxy }) === "direct";
  for (const entry of ["*", "updates.example.com", "example.com", ".example.com", "*.example.com", "EXAMPLE.com.", "x.org, example.com", "x.org example.com", "example.com:443"]) {
    assert.equal(bypassed(FEED, entry), true, entry);
  }
  for (const entry of ["", ",", "ample.com", "a.updates.example.com", "example.com:8443", "example.org", "."]) {
    assert.equal(bypassed(FEED, entry), false, entry);
  }
  assert.equal(bypassed("https://example.com:8443/", "example.com:8443"), true);
  for (const entry of ["203.0.113.7", "203.0.113.0/24"]) assert.equal(bypassed("https://203.0.113.7/", entry), true, entry);
  for (const entry of ["203.0.113.70", "203.0.114.0/24", "203.0.113.0/99", "203.0.113.0/", "0.113.7"]) assert.equal(bypassed("https://203.0.113.7/", entry), false, entry);
  for (const entry of ["2001:db8::7", "[2001:DB8:0::7]", "[2001:db8::7]:443", "2001:db8::/32"]) assert.equal(bypassed("https://[2001:db8::7]/", entry), true, entry);
  assert.equal(route(FEED, { NO_PROXY: "example.com" }), "direct", "over the system's proxy too");
  for (const url of ["http://127.0.0.1:8000/", "http://localhost/", "https://[::1]/"]) {
    assert.equal(route(url, { HTTPS_PROXY: "http://a:1", HTTP_PROXY: "http://a:1" }), "direct", url);
  }
});

test("the proxy error names its cause, where the proxy is set, and nothing else", () => {
  const route = resolveUpdateProxyRoute(new URL(FEED), { Https_Proxy: "http://u:canary-pw@proxy.corp:1" });
  assert.equal(route.kind === "proxy" ? route.variable : null, "Https_Proxy");
  assert.equal(
    describeUpdateErrorCause(new UpdateProxyError("ERR_TUNNEL_CONNECTION_FAILED", null)),
    "Error [ERR_TUNNEL_CONNECTION_FAILED]: Could not reach the update server through your proxy. Check your proxy settings, then try again.",
  );
  assert.equal(
    describeUpdateErrorCause(new UpdateProxyError("ERR_TIMED_OUT", "HTTPS_PROXY")),
    "Error [ERR_TIMED_OUT]: Could not reach the update server through your proxy, which HTTPS_PROXY sets. Correct HTTPS_PROXY, then restart GOAT.",
  );
});
