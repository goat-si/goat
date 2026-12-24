// Every state a host can report for a provider, and the one next step the welcome names for it.
import { describe, expect, it } from "vitest";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { isWelcomeReady, welcomeRows, welcomeSetupStep, type WelcomeSetupStep } from "./welcomeProviders.logic.ts";

type Probe = Partial<ServerProviderEntry["probe"]>;
const MODELS = [{ slug: "model-a", name: "Model A" }] as unknown as ServerProviderEntry["probe"]["models"];
const both = { canAuthenticate: true, canInstall: true };
const neither = { canAuthenticate: false, canInstall: false };

function entry(probe: Probe, extra: Partial<ServerProviderEntry> = {}): ServerProviderEntry {
  return {
    instanceId: "codex", driver: "codex", enabled: true, capabilities: {}, setup: both, ...extra,
    probe: { installed: true, version: "1.0.0", status: "ready", auth: { status: "authenticated" }, models: MODELS, checkedAt: "2026-12-24T00:00:00Z", ...probe },
  } as unknown as ServerProviderEntry;
}
const missing: Probe = { installed: false, version: null, cli: "missing", status: "error", auth: { status: "unknown" }, models: [] };
const signedOut: Probe = { auth: { status: "unauthenticated" } };

const CASES: ReadonlyArray<readonly [what: string, entry: ServerProviderEntry | undefined, step: WelcomeSetupStep]> = [
  ["the host did not list it", undefined, "recheck"],
  ["signed in", entry({}), "ready"],
  // The host derives loginState for every ready row, so it proves nothing about the sign-in.
  ["ready behind a gateway that hides the account", entry({ auth: { status: "unknown", loginState: "signed_in", source: "enterprise_gateway" } as never }), "ready_unverified"],
  ["ready without saying whether anyone is signed in", entry({ auth: { status: "unknown" } }), "ready_unverified"],
  ["signed in, no models listed", entry({ models: [] }), "no_models"],
  ["signed out", entry(signedOut), "sign_in"],
  ["signed out and unable to start without a sign-in", entry({ ...signedOut, status: "error" }), "sign_in"],
  ["signed out, sign-in only outside GOAT", entry(signedOut, { setup: neither }), "sign_in_manual"],
  ["signed out on a host that does not say it can sign in", entry(signedOut, { setup: undefined as never }), "sign_in_manual"],
  ["an expired sign-in", entry({ auth: { status: "authenticated", expired: true } }), "sign_in"],
  ["an account that needs a plan", entry({ auth: { status: "authenticated", planRequired: true } }), "attention"],
  ["a sign-in link waiting for an answer", entry({ auth: { status: "unknown", action: { type: "url", elicitationId: "e", url: "https://example.com", message: "m" } as never } }), "attention"],
  ["an account the host refuses until it signs in again", entry({}, { accountHealth: { closedReason: "needs_reauth" } as never }), "sign_in"],
  ["a paused account", entry({}, { accountHealth: { closedReason: "paused" } as never }), "attention"],
  ["a deactivated account", entry({}, { accountHealth: { closedReason: "account_deactivated" } as never }), "attention"],
  ["missing, GOAT can install it", entry(missing), "install"],
  ["missing, GOAT cannot install it", entry(missing, { setup: neither }), "install_manual"],
  ["missing, switched off by GOAT for that reason", entry({ ...missing, status: "disabled" }, { enabled: false }), "install"],
  ["the missing Antigravity runtime, which names no CLI", entry({ ...missing, cli: undefined as never }, { instanceId: "antigravity", driver: "antigravity", setup: { canAuthenticate: true, canInstall: false } }), "install_manual"],
  ["switched off by the person", entry({ status: "disabled", version: null, models: [], auth: { status: "unknown" } }, { enabled: false }), "turn_on"],
  ["just switched on, the check has not run yet", entry({ status: "disabled", version: null, models: [], auth: { status: "unknown" } }), "recheck"],
  ["the check is running", entry({ status: "warning", message: "Checking status…", version: null, models: [], auth: { status: "unknown", loginState: "logged_out" } }), "checking"],
  ["installed and broken", entry({ status: "error", auth: { status: "unknown" }, message: "codex exited with code 1" }), "repair"],
  ["installed and broken, GOAT cannot reinstall it", entry({ status: "error", auth: { status: "unknown" } }, { setup: neither }), "repair_manual"],
  ["a broken Antigravity, whose installer refuses to run over a copy", entry({ status: "error", auth: { status: "unknown" } }, { instanceId: "antigravity", driver: "antigravity" }), "repair_manual"],
  ["broken in a way a reinstall cannot fix", entry({ status: "error", auth: { status: "unknown" }, message: "Failed to materialize the Codex shadow home" }), "attention"],
  ["the check failed before it found the provider", entry({ status: "error", version: null, models: [], auth: { status: "unknown" }, message: "The check timed out." }), "recheck"],
  ["a failed check that could not tell about the install", entry({ status: "error", installed: false, auth: { status: "unknown" } }), "recheck"],
  ["installed, the check could not tell about the sign-in", entry({ status: "warning", models: [], auth: { status: "unknown", loginState: "logged_out" }, message: "Account access is not checked yet." }), "sign_in_check"],
  ["the same where GOAT cannot sign in", entry({ status: "warning", auth: { status: "unknown" } }, { setup: neither }), "recheck"],
  ["a check that answered too slowly to find the provider", entry({ status: "warning", version: null, models: [], auth: { status: "unknown" }, message: "Codex answered too slowly." }), "recheck"],
  ["a warning on a signed-in provider", entry({ status: "warning", message: "An update is available." }), "ready"],
];

describe("the next step for a provider in the welcome", () => {
  it.each(CASES)("%s", (_what, e, step) => {
    expect(welcomeSetupStep(e)).toBe(step);
  });

  it("counts a provider as ready only when a new thread can start on it", () => {
    const ready = CASES.filter(([, e]) => isWelcomeReady(e)).map(([what]) => what);
    expect(ready).toEqual([
      "signed in",
      "ready behind a gateway that hides the account",
      "ready without saying whether anyone is signed in",
      "a warning on a signed-in provider",
    ]);
  });

  it("shows the account that is furthest along when a provider has several", () => {
    const off = entry({ status: "disabled", version: null, models: [], auth: { status: "unknown" } }, { enabled: false });
    const work = { ...entry({ auth: { status: "unknown" } }), instanceId: "codex_work" };
    expect(welcomeRows([off, work]).find((row) => row.driver === "codex")?.entry?.instanceId).toBe("codex_work");
  });
});
