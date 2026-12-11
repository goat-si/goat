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

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const webDir = path.resolve(__dirname, "../..");
const repoRoot = path.resolve(webDir, "../..");
const deployWorkflowPath = path.join(repoRoot, ".github", "workflows", "web-app-deploy.yml");
const headersPath = path.join(webDir, "public", "_headers");
const indexHtmlPath = path.join(webDir, "index.html");
const buildHostedScriptPath = path.join(webDir, "scripts", "build-hosted.mjs");
const appTsxPath = path.join(webDir, "src", "App.tsx");

const VALID_NODE_ID = "a2b3c4d5e6f7g2h3i4j5k6l7m2";

function extractWorkflowStep(yaml: string, stepName: string): { readonly stepBlock: string; readonly runScript: string } {
  const start = yaml.indexOf(`- name: ${stepName}`);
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

function extractResolveTargetStep(yaml: string): { readonly stepBlock: string; readonly runScript: string } {
  return extractWorkflowStep(yaml, "Resolve deploy target");
}

function runWorkflowBash(
  script: string,
  envOverrides: Record<string, string>,
): { readonly status: number; readonly outputFile: string; readonly summaryFile: string; readonly stdout: string; readonly stderr: string } {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "goat2-deploy-test-"));
  const outPath = path.join(tmpDir, "github_output.txt");
  const summaryPath = path.join(tmpDir, "github_summary.md");
  fs.writeFileSync(outPath, "", "utf8");
  fs.writeFileSync(summaryPath, "", "utf8");
  try {
    const stdout = execFileSync("bash", ["-c", script], {
      env: {
        PATH: process.env.PATH ?? "/usr/bin:/bin",
        GITHUB_OUTPUT: outPath,
        GITHUB_STEP_SUMMARY: summaryPath,
        ...envOverrides,
      },
      stdio: ["ignore", "pipe", "pipe"],
    }).toString("utf8");
    return {
      status: 0,
      outputFile: fs.readFileSync(outPath, "utf8"),
      summaryFile: fs.readFileSync(summaryPath, "utf8"),
      stdout,
      stderr: "",
    };
  } catch (err) {
    const e = err as { status?: number; stdout?: Buffer; stderr?: Buffer };
    return {
      status: e.status ?? 1,
      outputFile: fs.readFileSync(outPath, "utf8"),
      summaryFile: fs.readFileSync(summaryPath, "utf8"),
      stdout: e.stdout ? e.stdout.toString("utf8") : "",
      stderr: e.stderr ? e.stderr.toString("utf8") : "",
    };
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

function runResolveTargetBash(
  script: string,
  envOverrides: Record<string, string>,
): { readonly status: number; readonly outputFile: string; readonly stderr: string } {
  return runWorkflowBash(script, envOverrides);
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
    expect(validStableTag.outputFile).toContain("release_tag=goat2-v0.1.0\n");
  });

  it("fails loud on goat-si/goat when Cloudflare secrets are missing while staying fork-safe on tag push", () => {
    const yaml = fs.readFileSync(deployWorkflowPath, "utf8");
    const { stepBlock, runScript } = extractWorkflowStep(yaml, "Deploy to Cloudflare Pages");
    expect(stepBlock).toContain("REPOSITORY: ${{ github.repository }}");

    const baseEnv = {
      CLOUDFLARE_API_TOKEN: "",
      CLOUDFLARE_ACCOUNT_ID: "",
      CHANNEL: "nightly",
      PROJECT: "goat2-web",
      BRANCH: "goat2",
      DOMAIN: "nightly.app.trygoat.ai",
      RELEASE_TAG: "goat2-v0.1.0-nightly.20261210.4",
      COMMIT_SHA: "3aaaf1a367ffbcca143b21259acb17186612971a",
      BUILT_AT: "2026-12-10T15:00:00Z",
    };

    // Official repo tag push MUST fail loudly instead of silently exiting 0.
    const officialTag = runWorkflowBash(runScript, {
      ...baseEnv,
      EVENT_NAME: "push",
      REPOSITORY: "goat-si/goat",
    });
    expect(officialTag.status).toBe(1);
    expect(officialTag.stderr).toContain("CLOUDFLARE_API_TOKEN, CLOUDFLARE_ACCOUNT_ID");
    expect(officialTag.summaryFile).toContain("Hosted Web Deploy Blocked (Missing Secrets)");

    // Fork tag push stays safe (warns, writes summary, exits 0).
    const forkTag = runWorkflowBash(runScript, {
      ...baseEnv,
      EVENT_NAME: "push",
      REPOSITORY: "contributor/goat",
    });
    expect(forkTag.status).toBe(0);
    expect(forkTag.stdout).toContain("::warning::Skipping Cloudflare Pages upload on fork contributor/goat");
    expect(forkTag.summaryFile).toContain("Hosted Web Deploy Skipped (Fork Without Cloudflare Secrets)");

    // Explicit workflow_dispatch always fails when secrets are missing, even on a fork.
    const forkDispatch = runWorkflowBash(runScript, {
      ...baseEnv,
      EVENT_NAME: "workflow_dispatch",
      REPOSITORY: "contributor/goat",
    });
    expect(forkDispatch.status).toBe(1);
    expect(forkDispatch.summaryFile).toContain("Hosted Web Deploy Blocked (Missing Secrets)");
  });
});

describe("Wave 9 P1-6: _headers & build-hosted.mjs CSP pinning, cache rules, and version.json verification", () => {
  it("pins 158-180-76-7.sslip.io, enables blob connect/media-src, and deduplicates Cache-Control in _headers", () => {
    const headers = fs.readFileSync(headersPath, "utf8");
    expect(headers).toContain("connect-src 'self' blob:");
    expect(headers).toContain("media-src 'self' blob: data:");
    expect(headers).toContain("https://auth.trygoat.ai");
    expect(headers).toContain("https://relay.trygoat.ai");
    expect(headers).toContain("wss://relay.trygoat.ai");
    expect(headers).toContain("https://158-180-76-7.sslip.io");
    expect(headers).toContain("wss://158-180-76-7.sslip.io");
    expect(headers).toContain("Cache-Control: no-store");
    expect(headers).toContain("! Cache-Control");
    expect(headers).toContain("Cache-Control: public, max-age=31536000, immutable");
    expect(headers.match(/^\s*Cache-Control:\s*no-store\s*$/gm)?.length).toBe(1);
    expect(headers).not.toMatch(/\*\.sslip\.io/i);
    expect(headers).not.toMatch(/\*\.nip\.io/i);
  });

  it("verifies build-hosted.mjs version.json helpers and fail-closed CSP/headers checks", async () => {
    const mod = (await import(buildHostedScriptPath)) as {
      HOSTED_META_CSP?: string;
      rewriteHostedMetaCsp?: (html: string) => string;
      verifyHostedHtmlCsp?: (html: string) => void;
      verifyHostedHeaders?: (headers: string) => void;
      buildHostedVersionPayload?: (env: Record<string, string>, now?: Date) => Record<string, unknown>;
      verifyHostedVersionJson?: (raw: string, expectedCommit?: string) => Record<string, unknown>;
    };

    expect(typeof mod.HOSTED_META_CSP).toBe("string");
    expect(mod.HOSTED_META_CSP).toContain("connect-src 'self' blob:");
    expect(mod.HOSTED_META_CSP).toContain("media-src 'self' blob: data:");
    expect(mod.HOSTED_META_CSP).toContain("https://158-180-76-7.sslip.io");
    expect(mod.HOSTED_META_CSP).toContain("wss://158-180-76-7.sslip.io");
    expect(mod.HOSTED_META_CSP).not.toMatch(/\*\.sslip\.io/i);
    expect(mod.HOSTED_META_CSP).not.toMatch(/\*\.nip\.io/i);

    const payload = mod.buildHostedVersionPayload!(
      {
        VITE_GOAT2_COMMIT: "3AAAF1A367FFBCCA143B21259ACB17186612971A",
        VITE_GOAT2_CHANNEL: "nightly",
        VITE_GOAT2_BUILT_AT: "2026-12-10T15:00:00Z",
        VITE_GOAT2_RELEASE_TAG: "goat2-v0.1.0-nightly.20261210.4",
      },
      new Date("2026-12-10T15:00:00Z"),
    );
    expect(payload).toEqual({
      commit: "3aaaf1a367ffbcca143b21259acb17186612971a",
      shortCommit: "3aaaf1a",
      channel: "nightly",
      builtAt: "2026-12-10T15:00:00Z",
      releaseTag: "goat2-v0.1.0-nightly.20261210.4",
    });
    expect(() => mod.verifyHostedVersionJson!(JSON.stringify(payload), "3aaaf1a367ffbcca143b21259acb17186612971a")).not.toThrow();
    expect(() => mod.verifyHostedVersionJson!(JSON.stringify(payload), "deadbeef")).toThrow();
    expect(() => mod.verifyHostedVersionJson!(JSON.stringify({ ...payload, channel: "staging" }))).toThrow();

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

    // Real _headers passes; duplicate Cache-Control: no-store, wildcard DDNS, or missing pinned relay origin fail closed
    const realHeaders = fs.readFileSync(headersPath, "utf8");
    expect(() => mod.verifyHostedHeaders!(realHeaders)).not.toThrow();
    expect(() =>
      mod.verifyHostedHeaders!(`${realHeaders}\n/index.html\n  Cache-Control: no-store\n`),
    ).toThrow(/duplicate/i);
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

  it("reads #node=&pair= before scrubbing a live Location whose hash replaceState clears (deep-link pairing)", () => {
    // window.location is live: after history.replaceState the same object reports hash "".
    const loc = {
      pathname: "/workspace",
      search: "",
      hash: `#node=${VALID_NODE_ID}&pair=sec_live_123&relay=https%3A%2F%2F158-180-76-7.sslip.io`,
    };
    const replaceState = vi.fn((_data: unknown, _unused: string, url?: string | URL | null) => {
      loc.hash = "";
      expect(url).toBe("/workspace");
    });
    expect(extractAndStripPairingFragment(loc, { replaceState })).toEqual({
      nodeId: VALID_NODE_ID,
      secret: "sec_live_123",
      relayUrl: "https://158-180-76-7.sslip.io",
    });
    expect(replaceState).toHaveBeenCalledTimes(1);
    expect(loc.hash).toBe("");
    expect(consumePendingPairingFragment()?.secret).toBe("sec_live_123");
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
