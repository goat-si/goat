// discipline-allow: test-bloat-ratio security tests in src/__tests__/ verify src/{ipHostPolicy,urlGuard,selfOriginDomGuard}.ts
import * as vm from "node:vm";
import { describe, expect, it } from "vitest";
import ranges from "../../../../packages/secret-redaction/test/networkRangeCases.json" with { type: "json" };
import {
  buildSelfOriginDomProbeExpression,
  parseSelfOriginDomProbe,
} from "../selfOriginDomGuard.ts";
import { NetworkNavigationGuard, type NetworkViolation } from "../networkGuard.ts";
import { classifyIpAddress, isUserReachableLocalOrVpnHost, UrlGuard } from "../urlGuard.ts";
import { makeDebuggerHarness, makeTab } from "./testHelpers.ts";
import cases from "./urlGuardSsrfCases.json" with { type: "json" };

interface FakeElement {
  readonly selectors: ReadonlySet<string>;
  readonly src?: string;
  readonly contentDocument?: FakeDocument | null;
  readonly shadowRoot?: FakeDocument | null;
  getAttribute(name: string): string | null;
}

interface FakeDocument {
  readonly elements: readonly FakeElement[];
  readonly iframes?: readonly FakeElement[];
  readonly shadowHosts?: readonly FakeElement[];
  readonly location?: { readonly href: string };
  querySelector(selector: string): FakeElement | null;
  querySelectorAll(selector: string): readonly FakeElement[];
}

function makeFakeElement(opts: {
  readonly selectors?: readonly string[];
  readonly src?: string;
  readonly contentDocument?: FakeDocument | null;
  readonly shadowRoot?: FakeDocument | null;
} = {}): FakeElement {
  const set = new Set(opts.selectors ?? []);
  return {
    selectors: set,
    ...(opts.src !== undefined ? { src: opts.src } : {}),
    ...(opts.contentDocument !== undefined ? { contentDocument: opts.contentDocument } : {}),
    ...(opts.shadowRoot !== undefined ? { shadowRoot: opts.shadowRoot } : {}),
    getAttribute(name: string): string | null {
      return name === "src" ? (opts.src ?? null) : null;
    },
  };
}

function makeFakeDocument(opts: {
  readonly elements?: readonly FakeElement[];
  readonly iframes?: readonly FakeElement[];
  readonly shadowHosts?: readonly FakeElement[];
  readonly href?: string;
} = {}): FakeDocument {
  const elements = opts.elements ?? [];
  const iframes = opts.iframes ?? [];
  const shadowHosts = opts.shadowHosts ?? [];
  return {
    elements,
    iframes,
    shadowHosts,
    ...(opts.href !== undefined ? { location: { href: opts.href } } : {}),
    querySelector(selector: string): FakeElement | null {
      return elements.find((el) => el.selectors.has(selector)) ?? null;
    },
    querySelectorAll(selector: string): readonly FakeElement[] {
      return selector === "iframe, frame" ? iframes : shadowHosts;
    },
  };
}

function runDomProbe(doc: FakeDocument, ownBar?: FakeElement): unknown {
  const ctx = vm.createContext({
    document: doc,
    ...(ownBar !== undefined ? { __goat2OverlayHost: ownBar } : {}),
  });
  return vm.runInContext(buildSelfOriginDomProbeExpression(), ctx);
}

describe("linked personal browser SSRF & self-origin defense", () => {
  const guard = new UrlGuard();
  const allowed = (url: string) => guard.checkUrl(url).allowed;

  it("blocks metadata, embedded IPv6, GOAT self-origins, malformed URLs and obfuscated addresses while allowing local/VPN sites", () => {
    expect([...cases.blocked, ...cases.malformed].filter(allowed)).toEqual([]);
    expect([...cases.allowedLocalAndVpn, "https://example.com/path", "https://docs.goat.si/"].filter((url) => !allowed(url))).toEqual([]);
  });

  it("agrees with the host and Desktop on every special-use address range classification", () => {
    const literal = (ip: string) => "http://" + (ip.includes(":") ? "[" + ip + "]" : ip) + "/";
    expect([...ranges.loopback, ...ranges.blocked].filter((ip) => classifyIpAddress(ip) === "public")).toEqual([]);
    expect(
      [...ranges.loopback, ...ranges.blocked].filter(
        (ip) => !isUserReachableLocalOrVpnHost(ip) && allowed(literal(ip)),
      ),
    ).toEqual([]);
    expect(ranges.public.filter((ip) => classifyIpAddress(ip) !== "public" || !allowed(literal(ip)))).toEqual([]);
  });

  it("allows localhost, RFC1918, CGNAT/overlay VPN, ULA, and internal/VPN sites through UrlGuard and NetworkNavigationGuard", () => {
    const localGuard = new UrlGuard();
    const violations: NetworkViolation[] = [];
    const netGuard = new NetworkNavigationGuard(localGuard, {
      isTrackedOrAttachedTab: () => true,
      onViolation: (v) => violations.push(v),
    });
    const userReachable: ReadonlyArray<readonly [string, string]> = [
      ["http://localhost:3000/dashboard", "127.0.0.1"],
      ["http://127.0.0.1:8080/api", "127.0.0.1"],
      ["http://[::1]:5173/", "::1"],
      ["http://dev.localhost:4000/", "127.0.0.1"],
      ["http://10.0.0.5:8080/tracker", "10.0.0.5"],
      ["http://172.16.10.20/", "172.16.10.20"],
      ["http://192.168.1.50/", "192.168.1.50"],
      ["http://100.64.12.34:9000/", "100.64.12.34"],
      ["http://[fd12:3456:789a::10]/", "fd12:3456:789a::10"],
      ["https://metrics.tail1234.ts.net/", "100.64.0.42"],
      ["https://wiki.internal/docs", "10.20.30.40"],
      ["https://ci.corp/job/build", "10.20.30.41"],
      ["http://printer.local/", "192.168.1.200"],
      ["http://intranet/hr", "10.0.0.8"],
      ["https://docs.goat.si/getting-started", "93.184.216.34"],
    ];
    for (const [url, resolvedIp] of userReachable) {
      expect(localGuard.checkUrl(url).allowed, `checkUrl should allow ${url}`).toBe(true);
      expect(netGuard.inspectResolvedIp(10, url, resolvedIp, "web_request_response")).toBeNull();
    }
    expect(violations).toHaveLength(0);
  });

  it("blocks built-in GOAT control UI origins, control ports, desktop schemes, and custom self-origins fail-closed", () => {
    const localGuard = new UrlGuard();
    localGuard.setSelfOrigins(["https://goat.corp.internal", "http://10.0.1.50:8080/"]);
    localGuard.setAllowlistedPrivateHosts([
      "app.trygoat.ai",
      "127.0.0.1:3873",
      "goat.corp.internal:443",
      "10.0.1.50:8080",
      "169.254.169.254",
    ]);
    for (const url of [
      "https://app.trygoat.ai/",
      "https://nightly.app.trygoat.ai/threads/t1",
      "https://auth.trygoat.ai/oauth",
      "https://relay.trygoat.ai/",
      "https://app.goat.si/",
      "https://pair.goat.si/",
      "https://goat2.app/",
      "http://127.0.0.1:3873/",
      "http://localhost:3874/api/v1/threads",
      "http://[::1]:3875/",
      "http://10.0.0.5:3873/",
      "http://localhost:5733/",
      "http://127.0.0.1:17831/chrome-bridge",
      "https://goat.corp.internal/threads",
      "http://10.0.1.50:8080/settings",
      "goat2://app/threads",
      "goat2-dev://app/",
      "goat2-nightly://app/",
    ]) {
      expect(localGuard.checkUrl(url), `expected Layer 1 block: ${url}`).toMatchObject({
        allowed: false,
        nothingSent: true,
      });
      expect(localGuard.isSelfOriginUrl(url), `isSelfOriginUrl: ${url}`).toBe(true);
    }
    expect(localGuard.checkUrl("http://10.0.1.50:9090/metrics").allowed).toBe(true);
    // Reserved/non-routable special IPs can never be allowlisted either
    localGuard.setAllowlistedPrivateHosts(["0.0.0.0", "[::]", "224.0.0.1", "[::ffff:127.0.0.1]"]);
    for (const special of ["http://0.0.0.0/", "http://[::]/", "http://224.0.0.1/", "http://[::ffff:127.0.0.1]/"]) {
      expect(localGuard.checkUrl(special)).toMatchObject({ allowed: false, code: "blocked_host", nothingSent: true });
    }
  });

  it("detects GOAT boot shell, mounted UI, and framed GOAT UI via isolated-world DOM probe without flagging controlBar", () => {
    const overlayEl = makeFakeElement({ selectors: ["[data-goat2-composer]"] });
    const normalDoc = makeFakeDocument({ href: "http://localhost:3000/app", elements: [overlayEl] });
    expect(runDomProbe(normalDoc, overlayEl)).toEqual({
      isGoatControlUi: false,
      marker: null,
      matchedInEmbeddedFrame: false,
      frameUrls: [],
      locationHref: "http://localhost:3000/app",
      incomplete: false,
      crossOriginFrames: 0,
    });

    const bootDoc = makeFakeDocument({
      href: "https://goat.custom-proxy.corp/",
      elements: [makeFakeElement({ selectors: ['[data-boot-shell="html"]', 'script[src="/theme-boot.js"]'] })],
    });
    expect(runDomProbe(bootDoc)).toMatchObject({
      isGoatControlUi: true,
      marker: '[data-boot-shell="html"]',
    });

    const mountedDoc = makeFakeDocument({
      href: "http://10.0.2.15:8443/",
      elements: [makeFakeElement({ selectors: ["[data-host-shell] [data-host-app]"] })],
    });
    expect(runDomProbe(mountedDoc)).toMatchObject({
      isGoatControlUi: true,
      marker: "[data-host-shell] [data-host-app]",
    });

    const innerGoat = makeFakeDocument({
      elements: [makeFakeElement({ selectors: ["[data-goat2-timeline-root]"] })],
    });
    const outerSameOrigin = makeFakeDocument({
      href: "http://10.0.2.15:8443/wrapper",
      iframes: [makeFakeElement({ src: "/proxied-goat", contentDocument: innerGoat })],
    });
    expect(runDomProbe(outerSameOrigin)).toMatchObject({
      isGoatControlUi: true,
      marker: "[data-goat2-timeline-root]",
    });

    const outerCrossOrigin = makeFakeDocument({
      href: "https://evil.example/frame",
      iframes: [makeFakeElement({ src: "https://app.trygoat.ai/threads", contentDocument: null })],
    });
    expect(runDomProbe(outerCrossOrigin)).toMatchObject({
      isGoatControlUi: false,
      frameUrls: ["https://app.trygoat.ai/threads"],
    });
  });

  it("blocks custom/proxied GOAT UI across attach, screenshot, read, input, iframes, and probe failures, poisoning Layer 1", async () => {
    const proxiedUrl = "https://my-goat-proxy.corp/threads/secret";
    const onAttach = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, proxiedUrl)]]),
      selfOriginProbeResult: {
        isGoatControlUi: true,
        marker: "[data-goat2-composer]",
        frameUrls: [],
        locationHref: proxiedUrl,
      },
    });
    await expect(onAttach.dbg.attachTab(10)).rejects.toMatchObject({
      code: "blocked_host",
      nothingSent: true,
    });
    expect(onAttach.dbg.isAttached(10)).toBe(false);
    expect(onAttach.detachSpy).toHaveBeenCalledWith({ tabId: 10 });
    expect(onAttach.urlGuard.checkUrl(proxiedUrl)).toMatchObject({
      allowed: false,
      code: "blocked_host",
      nothingSent: true,
    });

    let probeResult = {
      isGoatControlUi: false,
      marker: null as string | null,
      frameUrls: [] as string[],
      locationHref: "http://10.0.0.5:8080/home",
    };
    const navHarness = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "http://10.0.0.5:8080/home")]]),
      selfOriginProbePassThrough: true,
      sendCommandImpl: async (_target, method, params) => {
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
        if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
        if (
          method === "Runtime.evaluate" &&
          typeof params?.["expression"] === "string" &&
          params["expression"].includes("__goat2SelfOriginDomProbe")
        ) {
          return { result: { value: probeResult } };
        }
        return { data: "ok" };
      },
    });
    await navHarness.dbg.attachTab(10);
    await expect(navHarness.dbg.sendCommand(10, "Page.captureScreenshot")).resolves.toEqual({ data: "ok" });

    const proxied = "https://internal-goat.corp/dashboard";
    navHarness.tabs.set(10, makeTab(10, proxied));
    navHarness.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.frameNavigated", {
      frame: { id: "main", loaderId: "L2", url: proxied },
    });
    probeResult = {
      isGoatControlUi: true,
      marker: "[data-host-shell] [data-host-app]",
      frameUrls: [],
      locationHref: proxied,
    };
    const beforeShots = navHarness.sent.filter((c) => c.method === "Page.captureScreenshot").length;
    await expect(navHarness.dbg.sendCommand(10, "Page.captureScreenshot")).rejects.toMatchObject({
      code: "blocked_host",
      nothingSent: true,
    });
    expect(navHarness.sent.filter((c) => c.method === "Page.captureScreenshot").length).toBe(beforeShots);
    await expect(navHarness.dbg.sendCommand(10, "Accessibility.getFullAXTree")).rejects.toMatchObject({
      code: "blocked_host",
      nothingSent: true,
    });
    await expect(
      navHarness.dbg.sendCommand(10, "Input.dispatchMouseEvent", { type: "mousePressed", x: 10, y: 10 }),
    ).rejects.toMatchObject({ code: "blocked_host", nothingSent: true });

    const framed = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://attacker.example/clickjack")]]),
      selfOriginProbeResult: {
        isGoatControlUi: false,
        marker: null,
        frameUrls: ["http://127.0.0.1:3873/"],
        locationHref: "https://attacker.example/clickjack",
      },
    });
    await expect(framed.dbg.attachTab(10)).rejects.toMatchObject({ code: "blocked_host", nothingSent: true });

    const errored = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://unverifiable.example/")]]),
      selfOriginProbeError: true,
    });
    await expect(errored.dbg.attachTab(10)).rejects.toMatchObject({ code: "blocked_host", nothingSent: true });

    expect(parseSelfOriginDomProbe({})).toBeNull();
    expect(parseSelfOriginDomProbe({ result: { value: { wrong: true } } })).toBeNull();

    // Same-document SPA mount: clean at attach, then GOAT React shell mounts without a navigation event.
    let spaMounted = false;
    const spaHarness = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://spa-proxy.corp/app")]]),
      selfOriginProbePassThrough: true,
      sendCommandImpl: async (_target, method, params) => {
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
        if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
        if (method === "Runtime.evaluate" && String(params?.["expression"] ?? "").includes("__goat2SelfOriginDomProbe")) {
          return {
            result: {
              value: {
                isGoatControlUi: spaMounted,
                marker: spaMounted ? "[data-goat2-timeline-root]" : null,
                frameUrls: [],
                locationHref: "https://spa-proxy.corp/app",
                incomplete: false,
              },
            },
          };
        }
        return { data: "ok" };
      },
    });
    await spaHarness.dbg.attachTab(10);
    spaMounted = true;
    await expect(spaHarness.dbg.sendCommand(10, "Page.captureScreenshot")).rejects.toMatchObject({
      code: "blocked_host",
      nothingSent: true,
    });
    expect(spaHarness.sent.filter((c) => c.method === "Page.captureScreenshot")).toHaveLength(0);

    // Committed CDP frameTree child URL matching GOAT control UI fails closed even if DOM frameUrls is empty.
    const committedTree = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://outer.example/")] ]),
      selfOriginProbePassThrough: true,
      sendCommandImpl: async (_target, method, params) => {
        if (method === "Page.getFrameTree") {
          return {
            frameTree: {
              frame: { id: "main", url: "https://outer.example/" },
              childFrames: [{ frame: { id: "child", url: "https://app.trygoat.ai/embed", securityOrigin: "https://app.trygoat.ai" } }],
            },
          };
        }
        if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
        if (method === "Runtime.evaluate" && String(params?.["expression"] ?? "").includes("__goat2SelfOriginDomProbe")) {
          return { result: { value: { isGoatControlUi: false, marker: null, frameUrls: [], locationHref: "https://outer.example/", incomplete: false } } };
        }
        return {};
      },
    });
    await expect(committedTree.dbg.attachTab(10)).rejects.toMatchObject({ code: "blocked_host", nothingSent: true });

    // Incomplete DOM probe fails closed.
    const incompleteProbe = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://deep-frames.example/")]]),
      selfOriginProbeResult: {
        isGoatControlUi: false,
        marker: null,
        frameUrls: [],
        locationHref: "https://deep-frames.example/",
        incomplete: true,
      } as never,
    });
    await expect(incompleteProbe.dbg.attachTab(10)).rejects.toMatchObject({ code: "blocked_host", nothingSent: true });

    // Admitted child OOPIF session is probed before Page.captureScreenshot.
    const oopifHarness = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://host-app.corp/")]]),
      selfOriginProbePassThrough: true,
      sendCommandImpl: async (target, method, params) => {
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: target.sessionId ? "child" : "main" } } };
        if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
        if (method === "Runtime.evaluate" && String(params?.["expression"] ?? "").includes("__goat2SelfOriginDomProbe")) {
          const isChild = target.sessionId === "child-sess-1";
          return {
            result: {
              value: {
                isGoatControlUi: isChild,
                marker: isChild ? "[data-goat2-composer]" : null,
                locationHref: isChild ? "https://proxied-goat.corp/private/path?token=secret#frag" : "https://host-app.corp/",
                frameUrls: [],
                incomplete: false,
              },
            },
          };
        }
        return { data: "ok" };
      },
    });
    await oopifHarness.dbg.attachTab(10);
    oopifHarness.dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", {
      sessionId: "child-sess-1",
      targetInfo: { type: "iframe", url: "https://proxied-goat.corp/" },
    });
    let oopifErr: unknown;
    try {
      await oopifHarness.dbg.sendCommand(10, "Page.captureScreenshot");
    } catch (err) {
      oopifErr = err;
    }
    expect(oopifErr).toMatchObject({ code: "blocked_host", nothingSent: true });
    // Error carries canonical HTTP(S) origin only, never private path/query/fragment.
    expect(String((oopifErr as Error).message)).toContain("<origin=https://proxied-goat.corp>");
    expect(String((oopifErr as Error).message)).not.toMatch(/private|token=secret|#frag/u);
    expect(oopifHarness.sent.filter((c) => c.method === "Page.captureScreenshot")).toHaveLength(0);
    // Child OOPIF marker poisons the child origin, NOT the clean parent origin.
    expect(oopifHarness.urlGuard.checkUrl("https://proxied-goat.corp/").allowed).toBe(false);
    expect(oopifHarness.urlGuard.checkUrl("https://host-app.corp/").allowed).toBe(true);

    // Unverified cross-origin child frame (contentDocument null, no admitted OOPIF session) fails closed.
    const unverifiedCrossOrigin = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://host-app.corp/")]]),
      selfOriginProbePassThrough: true,
      sendCommandImpl: async (_target, method, params) => {
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
        if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
        if (method === "Runtime.evaluate" && String(params?.["expression"] ?? "").includes("__goat2SelfOriginDomProbe")) {
          return {
            result: {
              value: {
                isGoatControlUi: false,
                marker: null,
                frameUrls: ["https://unknown-embed.corp/"],
                locationHref: "https://host-app.corp/",
                incomplete: false,
                crossOriginFrames: 1,
              },
            },
          };
        }
        return { data: "ok" };
      },
    });
    await expect(unverifiedCrossOrigin.dbg.attachTab(10)).rejects.toMatchObject({ code: "blocked_host", nothingSent: true });

    // Navigation mid-screenshot discards the capture instead of returning stale pixels.
    let shotHarnessRef: ReturnType<typeof makeDebuggerHarness> | undefined;
    const shotHarness = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://host-app.corp/a")]]),
      selfOriginProbePassThrough: true,
      sendCommandImpl: async (_target, method, params) => {
        if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "main" } } };
        if (method === "Page.createIsolatedWorld") return { executionContextId: 1 };
        if (method === "Runtime.evaluate" && String(params?.["expression"] ?? "").includes("__goat2SelfOriginDomProbe")) {
          return { result: { value: { isGoatControlUi: false, marker: null, frameUrls: [], locationHref: "https://host-app.corp/a", incomplete: false, crossOriginFrames: 0 } } };
        }
        if (method === "Page.captureScreenshot") {
          shotHarnessRef?.dbg.handleDebuggerEvent({ tabId: 10 }, "Page.frameNavigated", {
            frame: { id: "main", loaderId: "L2", url: "https://host-app.corp/b" },
          });
          return { data: "stale-pixels" };
        }
        return {};
      },
    });
    shotHarnessRef = shotHarness;
    await shotHarness.dbg.attachTab(10);
    await expect(shotHarness.dbg.sendCommand(10, "Page.captureScreenshot")).rejects.toMatchObject({
      code: "stale_generation",
    });

    // Mixed-frame regression: root has 1 verified same-origin child (crossOriginFrames=0) AND 1 unrepresented
    // cross-origin iframe (crossOriginFrames=1 on root only) -> fails closed.
    const mixedFrames = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://host-app.corp/")]]),
      selfOriginProbePassThrough: true,
      sendCommandImpl: async (_target, method, params) => {
        if (method === "Page.getFrameTree") {
          return {
            frameTree: {
              frame: { id: "main", url: "https://host-app.corp/", securityOrigin: "https://host-app.corp" },
              childFrames: [{ frame: { id: "same-origin-child", url: "https://host-app.corp/sub", securityOrigin: "https://host-app.corp" } }],
            },
          };
        }
        if (method === "Page.createIsolatedWorld") return { executionContextId: params?.["frameId"] === "same-origin-child" ? 2 : 1 };
        if (method === "Runtime.evaluate" && String(params?.["expression"] ?? "").includes("__goat2SelfOriginDomProbe")) {
          const isMain = params?.["contextId"] === 1;
          return {
            result: {
              value: {
                isGoatControlUi: false,
                marker: null,
                matchedInEmbeddedFrame: false,
                frameUrls: isMain ? ["https://unknown-embed.corp/"] : [],
                locationHref: isMain ? "https://host-app.corp/" : "https://host-app.corp/sub",
                incomplete: false,
                crossOriginFrames: isMain ? 1 : 0,
              },
            },
          };
        }
        return {};
      },
    });
    await expect(mixedFrames.dbg.attachTab(10)).rejects.toMatchObject({ code: "blocked_host", nothingSent: true });

    // Clean same-origin wrapper containing one verified cross-origin OOPIF succeeds without double-counting.
    let admitWrappedOopif = false;
    const wrappedOopif = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://host-app.corp/")]]),
      selfOriginProbePassThrough: true,
      sendCommandImpl: async (target, method, params) => {
        if (method === "Page.getFrameTree") {
          if (target.sessionId === "sess-oo") {
            return { frameTree: { frame: { id: "oo-1", url: "https://widget.corp/", securityOrigin: "https://widget.corp" } } };
          }
          return {
            frameTree: {
              frame: { id: "main", url: "https://host-app.corp/", securityOrigin: "https://host-app.corp" },
              childFrames: [
                {
                  frame: { id: "wrapper", url: "https://host-app.corp/wrap", securityOrigin: "https://host-app.corp" },
                  childFrames: admitWrappedOopif
                    ? [{ frame: { id: "oo-1", url: "https://widget.corp/", securityOrigin: "https://widget.corp" } }]
                    : [],
                },
              ],
            },
          };
        }
        if (method === "Page.createIsolatedWorld") {
          if (!target.sessionId && params?.["frameId"] === "oo-1") throw new Error("OOPIF frame");
          return { executionContextId: params?.["frameId"] === "wrapper" ? 2 : 1 };
        }
        if (method === "Runtime.evaluate" && String(params?.["expression"] ?? "").includes("__goat2SelfOriginDomProbe")) {
          const isWrapper = !target.sessionId && params?.["contextId"] === 2;
          return {
            result: {
              value: {
                isGoatControlUi: false,
                marker: null,
                matchedInEmbeddedFrame: false,
                frameUrls: [],
                locationHref: target.sessionId ? "https://widget.corp/" : "https://host-app.corp/",
                incomplete: false,
                crossOriginFrames: isWrapper && admitWrappedOopif ? 1 : 0,
              },
            },
          };
        }
        return { data: "ok" };
      },
    });
    await wrappedOopif.dbg.attachTab(10);
    admitWrappedOopif = true;
    wrappedOopif.dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", {
      sessionId: "sess-oo",
      targetInfo: { type: "iframe", url: "https://widget.corp/" },
    });
    await expect(wrappedOopif.dbg.sendCommand(10, "DOM.getDocument")).resolves.toEqual({ data: "ok" });

    // Nested OOPIF reconciliation: parent -> child-1 -> child-2 succeeds when all sessions are admitted,
    // and fails closed when child-2's session is missing.
    let admitGrandchild = false;
    const nestedOopif = makeDebuggerHarness({
      tabs: new Map([[10, makeTab(10, "https://host-app.corp/")]]),
      selfOriginProbePassThrough: true,
      sendCommandImpl: async (target, method, params) => {
        if (method === "Page.getFrameTree") {
          if (!target.sessionId) {
            return {
              frameTree: {
                frame: { id: "main", url: "https://host-app.corp/", securityOrigin: "https://host-app.corp" },
                childFrames: admitGrandchild ? [{ frame: { id: "oo-1", url: "https://a.corp/", securityOrigin: "https://a.corp" } }] : [],
              },
            };
          }
          if (target.sessionId === "sess-1") {
            return {
              frameTree: {
                frame: { id: "oo-1", url: "https://a.corp/", securityOrigin: "https://a.corp" },
                childFrames: [{ frame: { id: "oo-2", url: "https://b.corp/", securityOrigin: "https://b.corp" } }],
              },
            };
          }
          return { frameTree: { frame: { id: "oo-2", url: "https://b.corp/", securityOrigin: "https://b.corp" } } };
        }
        if (method === "Page.createIsolatedWorld") {
          const fid = params?.["frameId"];
          if ((!target.sessionId && fid === "oo-1") || (target.sessionId === "sess-1" && fid === "oo-2")) {
            throw new Error("OOPIF frame owned by child session");
          }
          return { executionContextId: 1 };
        }
        if (method === "Runtime.evaluate" && String(params?.["expression"] ?? "").includes("__goat2SelfOriginDomProbe")) {
          return {
            result: {
              value: {
                isGoatControlUi: false,
                marker: null,
                matchedInEmbeddedFrame: false,
                frameUrls: [],
                locationHref: target.sessionId === "sess-2" ? "https://b.corp/" : target.sessionId === "sess-1" ? "https://a.corp/" : "https://host-app.corp/",
                incomplete: false,
                crossOriginFrames: target.sessionId === "sess-2" ? 0 : admitGrandchild ? 1 : 0,
              },
            },
          };
        }
        return { data: "ok" };
      },
    });
    await nestedOopif.dbg.attachTab(10);
    admitGrandchild = true;
    nestedOopif.dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", {
      sessionId: "sess-1",
      targetInfo: { type: "iframe", url: "https://a.corp/" },
    });
    // Without sess-2, oo-2 is unverified -> fails closed even on ordinary parent commands!
    await expect(nestedOopif.dbg.sendCommand(10, "DOM.getDocument")).rejects.toMatchObject({ code: "blocked_host", nothingSent: true });
    // Reattach with BOTH sess-1 and sess-2 admitted -> global 1-to-1 reconciliation succeeds!
    admitGrandchild = false;
    await nestedOopif.dbg.attachTab(10);
    admitGrandchild = true;
    nestedOopif.dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", {
      sessionId: "sess-1",
      targetInfo: { type: "iframe", url: "https://a.corp/" },
    });
    nestedOopif.dbg.handleDebuggerEvent({ tabId: 10 }, "Target.attachedToTarget", {
      sessionId: "sess-2",
      targetInfo: { type: "iframe", url: "https://b.corp/" },
    });
    await expect(nestedOopif.dbg.sendCommand(10, "DOM.getDocument")).resolves.toEqual({ data: "ok" });
  });
});
