import { describe, expect, it } from "vitest";
import { welcomeRows, welcomeStatus } from "./welcomeProviders.logic.ts";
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
