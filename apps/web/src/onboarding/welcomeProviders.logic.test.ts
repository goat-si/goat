import { describe, expect, it } from "vitest";
import {
  welcomeCliInstallCommand,
  welcomeCliSignInCommand,
  welcomeDetectionBadge,
  welcomeInstallState,
  welcomeProgressSummary,
  welcomeRows,
  welcomeStatus,
} from "./welcomeProviders.logic.ts";
import type { ServerProviderEntry } from "../providers/wire.ts";

const entry = (driver: string, installed = true, auth: "authenticated" | "unauthenticated" | "unknown" = "authenticated") => ({
  instanceId: driver, driver, enabled: true, capabilities: {}, probe: { installed, status: "ready", auth: { status: auth }, models: [], checkedAt: "2026-01-01T00:00:00Z" },
}) as unknown as ServerProviderEntry;

describe("welcome provider discovery", () => {
  it("always lists the three named providers and every other installed provider", () => {
    expect(welcomeRows([entry("grok"), entry("cursor"), entry("pi", false)]).map(x => x.driver)).toEqual(["claudeAgent", "codex", "antigravity", "grok", "cursor"]);
  });
  it("only marks installed authenticated probes connected", () => {
    expect(welcomeStatus(entry("codex"))).toBe("connected");
    expect(welcomeStatus(entry("codex", true, "unauthenticated"))).toBe("connect");
    expect(welcomeStatus(entry("codex", true, "unknown"))).toBe("unknown");
    expect(welcomeStatus({ ...entry("codex", false, "unknown"), probe: { ...entry("codex", false, "unknown").probe, status: "error" } })).toBe("unknown");
  });
});
it("interprets real missing CLI probes but leaves unchecked and failed checks unknown", () => {
  for (const driver of ["claudeAgent", "codex"]) { const e = entry(driver, false, "unknown"); expect(welcomeStatus({ ...e, probe: { ...e.probe, cli: "missing", status: "error" } })).toBe("install"); }
  const agy = entry("antigravity", false, "unknown"); expect(welcomeStatus({ ...agy, probe: { ...agy.probe, status: "error", message: "Antigravity ACP runtime is not installed. Install it in this environment's provider settings or set a custom ACP executable path. The Antigravity app, IDE, and CLI are separate installations." } })).toBe("install");
  const e = entry("codex", false, "unknown"); expect(welcomeStatus({ ...e, probe: { ...e.probe, status: "error" } })).toBe("unknown");
  // Switched off by the person: the host's placeholder row (installed: true) knows nothing about the install.
  const { cli: _cli, ...placeholder } = entry("codex").probe;
  expect(welcomeStatus({ ...entry("codex"), enabled: false, probe: { ...placeholder, status: "disabled", auth: { status: "unknown" } } })).toBe("unknown");
  // Switched off by GOAT because the check found it missing (issue 4258): install.
  expect(welcomeStatus({ ...e, enabled: false, probe: { ...e.probe, cli: "missing", status: "disabled" } })).toBe("install");
});
it("prefers an available instance while preserving other installed instances", () => { const absent = entry("codex", false, "unknown"); const ready = { ...entry("codex"), instanceId: "codex-personal" }; const rows = welcomeRows([absent, ready]); expect(rows[1]?.entry?.instanceId).toBe("codex-personal"); });

describe("welcome detection badges, install state, and CLI recipes", () => {
  it("never falsely marks user-disabled placeholder rows as installed or inflates 3-CLI count", () => {
    const disabledPlaceholder = {
      ...entry("claudeAgent", true, "unknown"),
      enabled: false,
      probe: { installed: true, status: "disabled", auth: { status: "unknown" }, models: [], checkedAt: "2026-01-01T00:00:00Z" },
    } as unknown as ServerProviderEntry;
    const missingCodex = {
      ...entry("codex", false, "unknown"),
      probe: { ...entry("codex", false, "unknown").probe, cli: "missing", status: "error" },
    } as unknown as ServerProviderEntry;
    const installedAgy = {
      ...entry("antigravity", true, "unauthenticated"),
      probe: { ...entry("antigravity", true, "unauthenticated").probe, version: "v1.5.30" },
    } as unknown as ServerProviderEntry;
    const extraGrok = entry("grok", true, "authenticated");

    expect(welcomeDetectionBadge(disabledPlaceholder, true)).toEqual({ kind: "unknown", version: null });
    expect(welcomeDetectionBadge(missingCodex, true)).toEqual({ kind: "not_installed", version: null });
    expect(welcomeDetectionBadge(installedAgy, true)).toEqual({ kind: "installed", version: "1.5.30" });
    expect(welcomeDetectionBadge(installedAgy, false)).toEqual({ kind: "checking", version: null });

    const rows = welcomeRows([disabledPlaceholder, missingCodex, installedAgy, extraGrok]);
    expect(welcomeProgressSummary(rows, true)).toEqual({
      installedCount: 1,
      connectedCount: 0,
      missingCount: 1,
      primaryTotal: 3,
    });
  });

  it("interprets install progress (indeterminate and clamped percent) and ignores stale failed state once installed", () => {
    const downloadingNull = {
      ...entry("codex", false, "unknown"),
      install: { driver: "codex", operationId: "op-1", phase: "downloading", downloadedBytes: 0, totalBytes: null, version: null, installedVersion: null, canRemove: false, message: "Waiting for another install to finish." },
    } as unknown as ServerProviderEntry;
    expect(welcomeInstallState(downloadingNull)).toEqual({
      kind: "installing",
      phase: "downloading",
      percent: null,
      version: null,
      operationId: "op-1",
      message: "Waiting for another install to finish.",
    });

    const downloadingPct = {
      ...entry("codex", false, "unknown"),
      install: { driver: "codex", operationId: "op-2", phase: "extracting", downloadedBytes: 75, totalBytes: 100, version: "0.99.0", installedVersion: null, canRemove: false, message: null },
    } as unknown as ServerProviderEntry;
    expect(welcomeInstallState(downloadingPct)).toEqual({
      kind: "installing",
      phase: "extracting",
      percent: 75,
      version: "0.99.0",
      operationId: "op-2",
      message: null,
    });

    const failedMissing = {
      ...entry("claudeAgent", false, "unknown"),
      probe: { ...entry("claudeAgent", false, "unknown").probe, cli: "missing", status: "error" },
      install: { driver: "claudeAgent", operationId: "op-3", phase: "failed", downloadedBytes: 0, totalBytes: null, version: null, installedVersion: null, canRemove: false, message: "Network unreachable" },
    } as unknown as ServerProviderEntry;
    expect(welcomeInstallState(failedMissing)).toEqual({ kind: "failed", message: "Network unreachable" });

    // Stale failed state after manual install must be ignored
    const staleFailed = {
      ...entry("claudeAgent", true, "authenticated"),
      install: { driver: "claudeAgent", operationId: "op-3", phase: "failed", downloadedBytes: 0, totalBytes: null, version: null, installedVersion: null, canRemove: false, message: "Old error" },
    } as unknown as ServerProviderEntry;
    expect(welcomeInstallState(staleFailed)).toEqual({ kind: "idle" });
  });

  it("returns exact official CLI install commands per platform and sign-in commands", () => {
    expect(welcomeCliInstallCommand("claudeAgent", "unix")).toBe("curl -fsSL https://claude.ai/install.sh | bash");
    expect(welcomeCliInstallCommand("claudeAgent", "windows")).toBe("irm https://claude.ai/install.ps1 | iex");
    expect(welcomeCliInstallCommand("codex", "unix")).toBe("npm install -g @openai/codex@latest");
    expect(welcomeCliInstallCommand("codex", "windows")).toBe("npm install -g @openai/codex@latest");
    expect(welcomeCliInstallCommand("antigravity", "unix")).toBe("curl -fsSL https://antigravity.google/cli/install.sh | bash");
    expect(welcomeCliInstallCommand("antigravity", "windows")).toBe("irm https://antigravity.google/cli/install.ps1 | iex");
    expect(welcomeCliInstallCommand("unknown", "unix")).toBeNull();

    expect(welcomeCliSignInCommand("codex", [])).toBe("codex login");
    expect(welcomeCliSignInCommand("claudeAgent", [])).toBe("claude auth login");
    expect(welcomeCliSignInCommand("antigravity", [])).toBeNull();
  });
});
