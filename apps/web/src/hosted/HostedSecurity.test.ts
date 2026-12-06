// @vitest-environment jsdom
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  __resetHostedWorkspaceStoreForTests,
  consumePendingPairingFragment,
  extractAndStripPairingFragment,
  getHostedWorkspaceSnapshot,
  isHostedBrowserOrigin,
} from "./hostedRuntime.ts";
import {
  buildRelayTunnelWsUrl,
  PenBrowserTransport,
  requestRelayWsTicket,
  type PenBrowserTransportConfig,
} from "./penBrowserTransport.ts";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.resolve(__dirname, "../..");
const repoRoot = path.resolve(webDir, "../..");
const deployWorkflowPath = path.join(repoRoot, ".github", "workflows", "web-app-deploy.yml");
const headersPath = path.join(webDir, "public", "_headers");
const indexHtmlPath = path.join(webDir, "index.html");
const buildHostedScriptPath = path.join(webDir, "scripts", "build-hosted.mjs");
const appTsxPath = path.join(webDir, "src", "App.tsx");

const VALID_NODE_ID = "a2b3c4d5e6f7g2h3i4j5k6l7m2";
const VALID_TICKET = "tkt_opaque_abc1234567890";

function extractResolveTargetStep(yaml: string): { readonly stepBlock: string; readonly runScript: string } {
  const start = yaml.indexOf("- name: Resolve deploy target");
  expect(start).toBeGreaterThan(-1);
  const rest = yaml.slice(start);
  const nextStepOffset = rest.indexOf("\n      - ", 1);
  const stepBlock = nextStepOffset > -1 ? rest.slice(0, nextStepOffset) : rest;
  const runMarker = "        run: |\n";
  const runIdx = stepBlock.indexOf(runMarker);
  expect(runIdx).toBeGreaterThan(-1);
  const rawScript = stepBlock.slice(runIdx + runMarker.length);
  const runScript = rawScript
    .split("\n")
    .map((line) => (line.startsWith("          ") ? line.slice(10) : line))
    .join("\n");
  return { stepBlock, runScript };
}

function runResolveTargetBash(
  script: string,
  envOverrides: Record<string, string>,
): { readonly status: number; readonly outputFile: string; readonly stderr: string } {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "goat2-deploy-test-"));
  const outPath = path.join(tmpDir, "github_output.txt");
  fs.writeFileSync(outPath, "", "utf8");
  try {
    execFileSync("bash", ["-c", script], {
      env: {
        PATH: process.env.PATH ?? "/usr/bin:/bin",
        GITHUB_OUTPUT: outPath,
        ...envOverrides,
      },
      stdio: ["ignore", "pipe", "pipe"],
    });
    return { status: 0, outputFile: fs.readFileSync(outPath, "utf8"), stderr: "" };
  } catch (err) {
    const e = err as { status?: number; stderr?: Buffer };
    return {
      status: e.status ?? 1,
      outputFile: fs.readFileSync(outPath, "utf8"),
      stderr: e.stderr ? e.stderr.toString("utf8") : "",
    };
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

beforeEach(() => {
  __resetHostedWorkspaceStoreForTests();
});

afterEach(() => {
  __resetHostedWorkspaceStoreForTests();
  vi.unstubAllEnvs();
  vi.restoreAllMocks();
});

describe("Wave 9 P1-5: web-app-deploy.yml bash & GITHUB_OUTPUT injection hardening", () => {
  it("never inlines GitHub ${{ ... }} expressions into any run: block and binds inputs via env:", () => {
    const yaml = fs.readFileSync(deployWorkflowPath, "utf8");
    const runBlocks = [...yaml.matchAll(/^[ \t]*run:\s*(?:\|[+-]?[ \t]*\n((?:[ \t]+.*\n?)*)|([^\n]+))/gm)];
    expect(runBlocks.length).toBeGreaterThan(0);
    for (const match of runBlocks) {
      const body = match[1] ?? match[2] ?? "";
      expect(body).not.toContain("${{");
    }

    const { stepBlock } = extractResolveTargetStep(yaml);
    expect(stepBlock).toContain("EVENT_NAME: ${{ github.event_name }}");
    expect(stepBlock).toContain("INPUT_CHANNEL: ${{ inputs.channel }}");
    expect(stepBlock).toContain("INPUT_SHA: ${{ inputs.sha }}");
    expect(stepBlock).toContain("REF_NAME: ${{ github.ref_name }}");
  });

  it("rejects newline/metacharacter/traversal refs and invalid channels fail-closed before writing GITHUB_OUTPUT", () => {
    const yaml = fs.readFileSync(deployWorkflowPath, "utf8");
    const { runScript } = extractResolveTargetStep(yaml);

    // Command substitution / shell metacharacter injection
    const cmdSub = runResolveTargetBash(runScript, {
      EVENT_NAME: "workflow_dispatch",
      INPUT_CHANNEL: "nightly",
      INPUT_SHA: "$(id)",
      REF_NAME: "goat2",
    });
    expect(cmdSub.status).not.toBe(0);
    expect(cmdSub.outputFile).toBe("");

    // GITHUB_OUTPUT newline injection attempting to overwrite project/branch
    const newlineInject = runResolveTargetBash(runScript, {
      EVENT_NAME: "workflow_dispatch",
      INPUT_CHANNEL: "nightly",
      INPUT_SHA: "abc1234\nproject=evil-project",
      REF_NAME: "goat2",
    });
    expect(newlineInject.status).not.toBe(0);
    expect(newlineInject.outputFile).toBe("");

    // Traversal sequence ".."
    const dotdot = runResolveTargetBash(runScript, {
      EVENT_NAME: "workflow_dispatch",
      INPUT_CHANNEL: "nightly",
      INPUT_SHA: "main..evil",
      REF_NAME: "goat2",
    });
    expect(dotdot.status).not.toBe(0);
    expect(dotdot.outputFile).toBe("");

    // Whitespace / option-like ref
    const leadingDash = runResolveTargetBash(runScript, {
      EVENT_NAME: "workflow_dispatch",
      INPUT_CHANNEL: "nightly",
      INPUT_SHA: "--upload-pack=evil",
      REF_NAME: "goat2",
    });
    expect(leadingDash.status).not.toBe(0);
    expect(leadingDash.outputFile).toBe("");

    // Invalid channel
    const badChannel = runResolveTargetBash(runScript, {
      EVENT_NAME: "workflow_dispatch",
      INPUT_CHANNEL: "staging",
      INPUT_SHA: "abc1234",
      REF_NAME: "goat2",
    });
    expect(badChannel.status).not.toBe(0);
    expect(badChannel.outputFile).toBe("");

    // Valid workflow_dispatch with explicit SHA
    const validDispatch = runResolveTargetBash(runScript, {
      EVENT_NAME: "workflow_dispatch",
      INPUT_CHANNEL: "production",
      INPUT_SHA: "95cad9adcc1",
      REF_NAME: "goat2",
    });
    expect(validDispatch.status).toBe(0);
    expect(validDispatch.outputFile).toContain("channel=production\n");
    expect(validDispatch.outputFile).toContain("project=goat2-web\n");
    expect(validDispatch.outputFile).toContain("branch=production\n");
    expect(validDispatch.outputFile).toContain("domain=app.trygoat.ai\n");
    expect(validDispatch.outputFile).toContain("ref=95cad9adcc1\n");

    // Valid workflow_dispatch with empty optional SHA
    const validEmptySha = runResolveTargetBash(runScript, {
      EVENT_NAME: "workflow_dispatch",
      INPUT_CHANNEL: "nightly",
      INPUT_SHA: "",
      REF_NAME: "goat2",
    });
    expect(validEmptySha.status).toBe(0);
    expect(validEmptySha.outputFile).toContain("channel=nightly\n");
    expect(validEmptySha.outputFile).toContain("ref=\n");

    // Valid tag push (nightly prerelease vs stable production)
    const validPrereleaseTag = runResolveTargetBash(runScript, {
      EVENT_NAME: "push",
      INPUT_CHANNEL: "",
      INPUT_SHA: "",
      REF_NAME: "goat2-v0.1.0-nightly.1",
    });
    expect(validPrereleaseTag.status).toBe(0);
    expect(validPrereleaseTag.outputFile).toContain("channel=nightly\n");
    expect(validPrereleaseTag.outputFile).toContain("ref=goat2-v0.1.0-nightly.1\n");

    const validStableTag = runResolveTargetBash(runScript, {
      EVENT_NAME: "push",
      INPUT_CHANNEL: "",
      INPUT_SHA: "",
      REF_NAME: "goat2-v0.1.0",
    });
    expect(validStableTag.status).toBe(0);
    expect(validStableTag.outputFile).toContain("channel=production\n");
    expect(validStableTag.outputFile).toContain("ref=goat2-v0.1.0\n");
  });
});

describe("Wave 9 P1-6: _headers & build-hosted.mjs CSP pinning and fail-closed verification", () => {
  it("pins 158-180-76-7.sslip.io (https + wss) and bans wildcard *.sslip.io / *.nip.io in _headers", () => {
    const headers = fs.readFileSync(headersPath, "utf8");
    expect(headers).toContain("https://auth.trygoat.ai");
    expect(headers).toContain("https://relay.trygoat.ai");
    expect(headers).toContain("wss://relay.trygoat.ai");
    expect(headers).toContain("https://158-180-76-7.sslip.io");
    expect(headers).toContain("wss://158-180-76-7.sslip.io");
    expect(headers).not.toMatch(/\*\.sslip\.io/i);
    expect(headers).not.toMatch(/\*\.nip\.io/i);
  });

  it("verifies build-hosted.mjs pins relay origins and fails closed on missing meta CSP or permissive/wildcard policies", async () => {
    const mod = (await import(buildHostedScriptPath)) as {
      HOSTED_META_CSP?: string;
      rewriteHostedMetaCsp?: (html: string) => string;
      verifyHostedHtmlCsp?: (html: string) => void;
      verifyHostedHeaders?: (headers: string) => void;
    };

    expect(typeof mod.HOSTED_META_CSP).toBe("string");
    expect(mod.HOSTED_META_CSP).toContain("https://158-180-76-7.sslip.io");
    expect(mod.HOSTED_META_CSP).toContain("wss://158-180-76-7.sslip.io");
    expect(mod.HOSTED_META_CSP).not.toMatch(/\*\.sslip\.io/i);
    expect(mod.HOSTED_META_CSP).not.toMatch(/\*\.nip\.io/i);

    expect(typeof mod.rewriteHostedMetaCsp).toBe("function");
    expect(typeof mod.verifyHostedHtmlCsp).toBe("function");
    expect(typeof mod.verifyHostedHeaders).toBe("function");

    // Rewriting real apps/web/index.html succeeds and passes verification
    const devHtml = fs.readFileSync(indexHtmlPath, "utf8");
    const hostedHtml = mod.rewriteHostedMetaCsp!(devHtml);
    expect(hostedHtml).toContain(`content="${mod.HOSTED_META_CSP}"`);
    expect(() => mod.verifyHostedHtmlCsp!(hostedHtml)).not.toThrow();

    // Missing meta CSP tag must fail closed
    expect(() => mod.rewriteHostedMetaCsp!("<html><head><title>No CSP</title></head></html>")).toThrow();

    // Unreplaced dev CSP tokens (ws: wss: / http: https:) must fail closed
    expect(() => mod.verifyHostedHtmlCsp!(devHtml)).toThrow();

    // Real _headers passes; wildcard DDNS or missing pinned relay origin must fail closed
    const realHeaders = fs.readFileSync(headersPath, "utf8");
    expect(() => mod.verifyHostedHeaders!(realHeaders)).not.toThrow();
    expect(() =>
      mod.verifyHostedHeaders!(realHeaders.replace("wss://158-180-76-7.sslip.io", "wss://*.sslip.io")),
    ).toThrow();
    expect(() =>
      mod.verifyHostedHeaders!(`${realHeaders}\n  # wss://*.nip.io`),
    ).toThrow();
    expect(() =>
      mod.verifyHostedHeaders!(realHeaders.replace("https://158-180-76-7.sslip.io ", "")),
    ).toThrow();
  });
});

describe("Wave 9 P1-7: PenBrowserTransport Bearer leak, ticket format, ws.extensions, and mandatory E2EE codec", () => {
  it("rejects non-loopback http:// and non-http(s) relayHttpBase in requestRelayWsTicket BEFORE calling fetch", async () => {
    const fetchMock = vi.fn();
    for (const badBase of ["http://relay.trygoat.ai", "http://evil.example", "javascript:alert(1)", "ftp://relay.trygoat.ai"]) {
      await expect(
        requestRelayWsTicket({
          relayHttpBase: badBase,
          nodeId: VALID_NODE_ID,
          entitlementJwt: "jwt_secret_must_never_leak",
          fetchImpl: fetchMock,
        }),
      ).rejects.toThrow("relay_insecure_scheme");
    }
    expect(fetchMock).not.toHaveBeenCalled();

    // Loopback http:// and https:// remain valid
    expect(buildRelayTunnelWsUrl("http://127.0.0.1:8080", `/v2/tunnel/${VALID_NODE_ID}`)).toBe(
      `ws://127.0.0.1:8080/v2/tunnel/${VALID_NODE_ID}`,
    );
    expect(buildRelayTunnelWsUrl("https://158-180-76-7.sslip.io", `/v2/tunnel/${VALID_NODE_ID}`)).toBe(
      `wss://158-180-76-7.sslip.io/v2/tunnel/${VALID_NODE_ID}`,
    );
  });

  it("validates body.ticket strictly against /^[A-Za-z0-9_-]{16,256}$/", async () => {
    for (const badTicket of ["short_15_chars_", "a".repeat(257), "tkt_valid_123456!@#", "tkt with spaces 12345"]) {
      await expect(
        requestRelayWsTicket({
          relayHttpBase: "https://relay.trygoat.ai",
          nodeId: VALID_NODE_ID,
          entitlementJwt: "jwt_ultra",
          fetchImpl: vi.fn(async () =>
            new Response(
              JSON.stringify({
                ticket: badTicket,
                expiresAtMs: Date.now() + 30_000,
                tunnelPath: `/v2/tunnel/${VALID_NODE_ID}`,
              }),
              { status: 200, headers: { "Content-Type": "application/json" } },
            ),
          ),
        }),
      ).rejects.toThrow("ws_ticket_malformed");
    }
  });

  it("fails closed when encodeFrame or decodeFrame E2EE codec is omitted and uses supplied codecs exclusively", async () => {
    expect(
      () =>
        new PenBrowserTransport({
          relayHttpBase: "https://relay.trygoat.ai",
          nodeId: VALID_NODE_ID,
          getEntitlementJwt: () => "jwt_ultra",
        } as unknown as PenBrowserTransportConfig),
    ).toThrow("pen_e2ee_codec_required");

    const encodedBytes = new Uint8Array([0xde, 0xad, 0xbe, 0xef]);
    const encodeFrame = vi.fn(() => encodedBytes);
    const decodedFrame = { type: "pong" } as unknown as import("../host/wire.ts").HostFrame;
    const decodeFrame = vi.fn(() => decodedFrame);
    const wsSend = vi.fn();
    let triggerOpen: (() => void) | null = null;
    let triggerMessage: ((data: unknown) => void) | null = null;

    const transport = new PenBrowserTransport({
      relayHttpBase: "https://relay.trygoat.ai",
      nodeId: VALID_NODE_ID,
      getEntitlementJwt: () => "jwt_ultra",
      encodeFrame,
      decodeFrame,
      fetchImpl: vi.fn(async () =>
        new Response(
          JSON.stringify({
            ticket: VALID_TICKET,
            expiresAtMs: Date.now() + 30_000,
            tunnelPath: `/v2/tunnel/${VALID_NODE_ID}`,
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        ),
      ),
      webSocketFactory: () => {
        const listeners = new Map<string, Array<(ev: unknown) => void>>();
        const fakeWs = {
          readyState: 1,
          protocol: "pen-v2",
          extensions: "",
          send: wsSend,
          close: vi.fn(),
          addEventListener: vi.fn((type: string, cb: (ev: unknown) => void) => {
            const list = listeners.get(type) ?? [];
            list.push(cb);
            listeners.set(type, list);
          }),
        };
        triggerOpen = () => {
          for (const cb of listeners.get("open") ?? []) cb({});
        };
        triggerMessage = (data: unknown) => {
          for (const cb of listeners.get("message") ?? []) cb({ data });
        };
        return fakeWs as unknown as WebSocket;
      },
    });
    const received = vi.fn();
    transport.onFrame(received);
    await vi.waitFor(() => {
      expect(triggerOpen).not.toBeNull();
    });
    triggerOpen!();
    transport.send({ type: "ping" } as unknown as import("../host/wire.ts").ClientFrame);
    expect(encodeFrame).toHaveBeenCalledTimes(1);
    expect(wsSend).toHaveBeenCalledWith(encodedBytes);

    triggerMessage!(new ArrayBuffer(8));
    expect(decodeFrame).toHaveBeenCalledTimes(1);
    expect(received).toHaveBeenCalledWith(decodedFrame);
    transport.close();
  });

  it("closes WebSocket with 4402 and refuses authentication when ws.extensions is non-empty on open", async () => {
    const refused = vi.fn();
    const closeSpy = vi.fn();
    let triggerOpen: (() => void) | null = null;
    const transport = new PenBrowserTransport({
      relayHttpBase: "https://relay.trygoat.ai",
      nodeId: VALID_NODE_ID,
      getEntitlementJwt: () => "jwt_ultra",
      encodeFrame: (frame) => new TextEncoder().encode(JSON.stringify(frame)),
      decodeFrame: () => null,
      fetchImpl: vi.fn(async () =>
        new Response(
          JSON.stringify({
            ticket: VALID_TICKET,
            expiresAtMs: Date.now() + 30_000,
            tunnelPath: `/v2/tunnel/${VALID_NODE_ID}`,
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        ),
      ),
      webSocketFactory: () => {
        const listeners = new Map<string, Array<(ev: unknown) => void>>();
        const fakeWs = {
          readyState: 1,
          protocol: "pen-v2",
          extensions: "permessage-deflate",
          send: vi.fn(),
          close: closeSpy,
          addEventListener: vi.fn((type: string, cb: (ev: unknown) => void) => {
            const list = listeners.get(type) ?? [];
            list.push(cb);
            listeners.set(type, list);
          }),
        };
        triggerOpen = () => {
          for (const cb of listeners.get("open") ?? []) cb({});
        };
        return fakeWs as unknown as WebSocket;
      },
    });
    transport.onRefusal(refused);
    await vi.waitFor(() => {
      expect(triggerOpen).not.toBeNull();
    });
    triggerOpen!();
    expect(closeSpy).toHaveBeenCalledWith(4402, expect.any(String));
    expect(refused).toHaveBeenCalledWith("authentication");
    expect(transport.state).toBe("closed");
    transport.close();
  });
});

describe("Wave 9 P2-3: #fragment validation & disabling ?fake= on hosted origins", () => {
  it("always scrubs #fragment and validates base32 nodeId + trusted relayUrl", () => {
    // Valid base32 nodeId + pinned 158-180-76-7.sslip.io relay
    const replaceState = vi.fn();
    const valid = extractAndStripPairingFragment(
      {
        pathname: "/workspace",
        search: "",
        hash: `#node=${VALID_NODE_ID}&pair=sec_98765&relay=https%3A%2F%2F158-180-76-7.sslip.io`,
      },
      { replaceState },
    );
    expect(valid).toEqual({
      nodeId: VALID_NODE_ID,
      secret: "sec_98765",
      relayUrl: "https://158-180-76-7.sslip.io",
    });
    expect(replaceState).toHaveBeenCalledWith(null, "", "/workspace");
    expect(consumePendingPairingFragment()).toEqual(valid);

    // Invalid nodeId is rejected AND #fragment is still scrubbed
    const replaceBadNode = vi.fn();
    const badNode = extractAndStripPairingFragment(
      {
        pathname: "/workspace",
        search: "?a=1",
        hash: "#node=node-mbp-hub&pair=sec_leak",
      },
      { replaceState: replaceBadNode },
    );
    expect(badNode).toBeNull();
    expect(replaceBadNode).toHaveBeenCalledWith(null, "", "/workspace?a=1");
    expect(consumePendingPairingFragment()).toBeNull();

    // Missing nodeId with leaked secret STILL scrubs #fragment
    const replaceMissingNode = vi.fn();
    expect(
      extractAndStripPairingFragment(
        { pathname: "/", search: "", hash: "#pair=leaked_only" },
        { replaceState: replaceMissingNode },
      ),
    ).toBeNull();
    expect(replaceMissingNode).toHaveBeenCalledWith(null, "", "/");

    // Untrusted relay URLs are rejected AND #fragment is still scrubbed
    for (const untrusted of [
      "http://evil.example",
      "https://evil.example",
      "javascript:alert(1)",
      "https://1.2.3.4.sslip.io",
      "https://eviltrygoat.ai",
    ]) {
      const replaceUntrusted = vi.fn();
      const res = extractAndStripPairingFragment(
        {
          pathname: "/",
          search: "",
          hash: `#node=${VALID_NODE_ID}&pair=sec_98765&relay=${encodeURIComponent(untrusted)}`,
        },
        { replaceState: replaceUntrusted },
      );
      expect(res).toBeNull();
      expect(replaceUntrusted).toHaveBeenCalledWith(null, "", "/");
      expect(consumePendingPairingFragment()).toBeNull();
    }

    // Loopback http:// relay is rejected on hosted origins, allowed in non-hosted local dev
    vi.stubEnv("VITE_GOAT2_HOSTED", "1");
    const replaceHostedLoopback = vi.fn();
    expect(
      extractAndStripPairingFragment(
        {
          pathname: "/",
          search: "",
          hash: `#node=${VALID_NODE_ID}&pair=sec_98765&relay=${encodeURIComponent("http://127.0.0.1:8080")}`,
        },
        { replaceState: replaceHostedLoopback },
      ),
    ).toBeNull();
    expect(replaceHostedLoopback).toHaveBeenCalledWith(null, "", "/");

    vi.stubEnv("VITE_GOAT2_HOSTED", "");
    const replaceLocalLoopback = vi.fn();
    expect(
      extractAndStripPairingFragment(
        {
          pathname: "/",
          search: "",
          hash: `#node=${VALID_NODE_ID}&pair=sec_98765&relay=${encodeURIComponent("http://127.0.0.1:8080")}`,
        },
        { replaceState: replaceLocalLoopback },
      ),
    ).toEqual({
      nodeId: VALID_NODE_ID,
      secret: "sec_98765",
      relayUrl: "http://127.0.0.1:8080",
    });
  });

  it("ignores all ?fake= scene overrides when isHostedBrowserOrigin() is true while preserving local dev", async () => {
    const appSource = fs.readFileSync(appTsxPath, "utf8");
    expect(appSource).toContain("applyHostedOriginSceneGate");

    const { applyHostedOriginSceneGate } = (await import("../App.tsx")) as {
      applyHostedOriginSceneGate?: (scene: string | null, hostedOrigin?: boolean) => string | null;
    };
    expect(typeof applyHostedOriginSceneGate).toBe("function");

    // Hosted origin ignores every ?fake= override and leaves hosted store inactive
    for (const fakeScene of ["hosted-workspace", "hosted-all-offline", "fleet-remote-mcp", "auth-gate", "2D0-1"]) {
      expect(applyHostedOriginSceneGate!(fakeScene, true)).toBeNull();
    }
    expect(getHostedWorkspaceSnapshot().active).toBe(false);
    expect(getHostedWorkspaceSnapshot().fakeScene).toBeNull();
    expect(isHostedBrowserOrigin({ hostname: "app.trygoat.ai" })).toBe(true);
    expect(isHostedBrowserOrigin({ hostname: "nightly.app.trygoat.ai" })).toBe(true);
    expect(isHostedBrowserOrigin({ hostname: "localhost" })).toBe(false);

    // Local dev preserves ?fake= override and activates fake hosted snapshot
    expect(applyHostedOriginSceneGate!("hosted-workspace", false)).toBe("hosted-workspace");
    expect(getHostedWorkspaceSnapshot().active).toBe(true);
    expect(getHostedWorkspaceSnapshot().fakeScene).toBe("hosted-workspace");
  }, 30_000); // cold dynamic import of ../App.tsx can exceed the 5 s default on a loaded CI runner
});
