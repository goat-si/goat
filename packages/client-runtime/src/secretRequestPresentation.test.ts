import * as NodeFS from "node:fs";
import { describe, expect, it } from "vite-plus/test";

import type { SecretRouteTrust } from "./secretRequestExtras.ts";
import {
  canSaveSecretToVault,
  IDENTITY_PROVIDER_HOSTS,
  isRouteDowngrade,
  PAYMENT_HOSTS,
  secretReceipt,
  secretRequestOrigin,
  secretRouteBadge,
  suggestedVaultChoice,
  type SecretRouteState,
} from "./secretRequestPresentation.ts";

const reported = (trust: Partial<SecretRouteTrust>): SecretRouteState => ({
  type: "reported",
  trust: { kind: "local", targetMachine: "studio", ...trust },
});

describe("secretRouteBadge", () => {
  it("shows the sealed relay only with a confirmed Pen lock", () => {
    expect(secretRouteBadge(reported({ kind: "pen_relay_sealed", penLockEnabled: true })).tier).toBe("pen_relay_sealed");
    for (const penLockEnabled of [false, undefined]) {
      const trust = penLockEnabled === undefined ? {} : { penLockEnabled };
      expect(secretRouteBadge(reported({ kind: "pen_relay_sealed", ...trust }))).toEqual({
        tier: "unverified",
        tone: "danger",
        inputLocked: true,
      });
    }
  });

  it("locks a required but missing Pen lock on any route", () => {
    expect(secretRouteBadge(reported({ kind: "direct_encrypted", penLockRequired: true })).inputLocked).toBe(true);
  });

  it("keeps an older host usable and locks a failed check", () => {
    const older = { type: "unsupported", forwarded: false, supportedBefore: false } as const;
    expect(secretRouteBadge(older)).toEqual({ tier: "not_reported", tone: "neutral", inputLocked: false });
    expect(secretRouteBadge({ type: "failed" }).inputLocked).toBe(true);
    expect(secretRouteBadge({ type: "checking" }).inputLocked).toBe(true);
  });

  it("asks before sending through a hub that cannot confirm sealing", () => {
    expect(secretRouteBadge({ type: "unsupported", forwarded: true, supportedBefore: false })).toEqual({
      tier: "hub_unsealed",
      tone: "warning",
      inputLocked: true,
      canUnlock: true,
    });
  });

  it("locks for good when a machine stops supporting the check", () => {
    for (const forwarded of [true, false]) {
      const badge = secretRouteBadge({ type: "unsupported", forwarded, supportedBefore: true });
      expect(badge).toEqual({ tier: "unverified", tone: "danger", inputLocked: true });
    }
  });

  it("warns without locking when the person must decide", () => {
    for (const kind of ["hub_web_relayed", "direct_unpinned_sas"] as const) {
      expect(secretRouteBadge(reported({ kind }))).toEqual({ tier: kind, tone: "warning", inputLocked: false });
    }
  });
});

describe("isRouteDowngrade", () => {
  it("stops on a weaker route, another machine or lost post-quantum protection", () => {
    const seen = reported({ kind: "direct_encrypted", pqNegotiated: true });
    expect(isRouteDowngrade(seen, seen)).toBe(false);
    expect(isRouteDowngrade(seen, reported({ kind: "hub_web_relayed", pqNegotiated: true }))).toBe(true);
    expect(isRouteDowngrade(seen, reported({ kind: "direct_encrypted", pqNegotiated: true, targetMachine: "x" }))).toBe(true);
    expect(isRouteDowngrade(seen, reported({ kind: "direct_encrypted" }))).toBe(true);
    expect(isRouteDowngrade(seen, { type: "failed" })).toBe(true);
    expect(isRouteDowngrade(reported({ kind: "hub_web_relayed" }), seen)).toBe(false);
  });
});

describe("secretReceipt", () => {
  it("says a value was delivered, never that it was entered on the page", () => {
    const base = { outcome: "answered", origin: "https://a.example" } as const;
    expect(secretReceipt(base).type).toBe("delivered_for_origin");
    expect(secretReceipt({ ...base, vaultItemName: "Work" }).type).toBe("vault_item_sent");
  });

  it("says one hour only when the host advertises it", () => {
    const file = { outcome: "answered", delivery: "file" } as const;
    expect(secretReceipt(file)).toEqual({ type: "file", maxHours: 24 });
    expect(secretReceipt({ ...file, fileTtlSeconds: 7200 })).toEqual({ type: "file", maxHours: 24 });
    expect(secretReceipt({ ...file, fileTtlSeconds: 3600 })).toEqual({ type: "file", maxHours: 1 });
  });

  it("offers saving for single values only", () => {
    expect([undefined, "secret", "login", "card", "code", "future"].map(canSaveSecretToVault)).toEqual([
      true, true, false, false, false, false,
    ]);
  });
});

describe("suggestedVaultChoice", () => {
  const choice = { id: "s1", name: "Work", origin: "https://app.example" };
  const base = { origin: "https://app.example/login", choices: [choice], vaultSkip: null, inputLocked: false };

  it("suggests the one matching item", () => {
    expect(suggestedVaultChoice(base)).toBe(choice);
    const local = { ...choice, origin: "http://localhost:3000" };
    expect(suggestedVaultChoice({ ...base, origin: "http://localhost:3000", choices: [local] })).toBe(local);
  });

  it.each([
    ["several accounts", { choices: [choice, { ...choice, id: "s2" }] }],
    ["another origin", { choices: [{ ...choice, origin: "https://other.example" }] }],
    ["no item origin", { choices: [{ id: "s1", name: "Work" }] }],
    ["plain http", { origin: "http://app.example", choices: [{ ...choice, origin: "http://app.example" }] }],
    ["a skip reason", { vaultSkip: "vault_locked" as const }],
    ["a locked input", { inputLocked: true }],
    ["a sign-in provider", { origin: "https://github.com", choices: [{ ...choice, origin: "https://github.com" }] }],
    ["a payment page", { origin: "https://pay.stripe.com", choices: [{ ...choice, origin: "https://pay.stripe.com" }] }],
  ])("suggests nothing for %s", (_name, patch) => {
    expect(suggestedVaultChoice({ ...base, ...patch })).toBeNull();
  });

  it("lists the same protected hosts as the host's own rules", () => {
    const source = NodeFS.readFileSync(
      new URL("../../../crates/goat2-host-secrets/src/blocked_hosts.rs", import.meta.url),
      "utf8",
    );
    const between = (start: string) => {
      const from = source.indexOf("pub const " + start);
      return source.slice(from, source.indexOf("\n];", from));
    };
    const hosts = (block: string) =>
      block
        .split("\n")
        .filter((line) => line.includes("_rule("))
        .map((line) => line.split('"')[1]);
    expect(hosts(between("IDENTITY_PROVIDER_HOSTS"))).toEqual(IDENTITY_PROVIDER_HOSTS);
    expect(hosts(between("PAYMENT_CHECKOUT_HOSTS"))).toEqual(PAYMENT_HOSTS);
  });
});

describe("secretRequestOrigin", () => {
  it("reads either name and reports a conflict only when they name different sites", () => {
    expect(secretRequestOrigin({ siteOrigin: "https://a.example" })).toEqual({ origin: "https://a.example", conflict: false });
    expect(secretRequestOrigin({ origin: "https://a.example" })).toEqual({ origin: "https://a.example", conflict: false });
    expect(secretRequestOrigin({ siteOrigin: "https://a.example/login", origin: "https://a.example" }).conflict).toBe(false);
    expect(secretRequestOrigin({ siteOrigin: "https://a.example", origin: "https://b.example" }).conflict).toBe(true);
    expect(secretRequestOrigin(null)).toEqual({ origin: undefined, conflict: false });
  });
});
