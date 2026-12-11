import { describe, it, expect, vi } from "vitest";
import { EnvironmentId, ProviderDriverKind, ProviderInstanceId, type ServerProvider } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { createProviderWorkspaceSnapshotRefreshAtomFamily } from "./runtime-overrides/client-runtime/providerSkills.ts";

it("retries an old host without a digest at most three times", async () => {
  vi.useFakeTimers({ now: Date.parse("2026-01-01T00:00:00Z") });
  const provider = { instanceId: ProviderInstanceId.make("codex"), driver: ProviderDriverKind.make("codex"), enabled: true, installed: true, version: "1", status: "ready", auth: { status: "authenticated" }, checkedAt: "2026-01-01T00:00:00Z", models: [], slashCommands: [{name: "compact"}], skills: [] } satisfies ServerProvider;
  const providers = Atom.make<ReadonlyArray<ServerProvider> | null>([provider]);
  const run = vi.fn(async () => AsyncResult.failure<{ providers: ReadonlyArray<ServerProvider> }, string>(Cause.fail("offline")));
  const family = createProviderWorkspaceSnapshotRefreshAtomFamily({ providers: () => providers, refreshProviders: { label: "refresh", run }, retryWithoutCatalogDigest: true });
  const registry = AtomRegistry.make();
  const unmount = registry.mount(family({ environmentId: EnvironmentId.make("local"), instanceId: provider.instanceId, cwd: "/work" }));
  try {
    await vi.advanceTimersByTimeAsync(30_000);
    expect(run).toHaveBeenCalledTimes(3);
    expect(registry.get(providers)?.[0]?.slashCommands).toEqual([{name: "compact"}]);
  } finally { unmount(); registry.dispose(); vi.useRealTimers(); }
});

it("retries old-host replies without snapshots and resets on digest changes", async () => {
  vi.useFakeTimers({ now: Date.parse("2026-01-01T00:10:00Z") });
  const provider = { instanceId: ProviderInstanceId.make("codex"), driver: ProviderDriverKind.make("codex"), enabled: true, installed: true, version: "1", status: "ready", auth: { status: "authenticated" }, checkedAt: "2026-01-01T00:00:00Z", models: [], slashCommands: [{name: "compact"}], skills: [] } satisfies ServerProvider;
  const providers = Atom.make<ReadonlyArray<ServerProvider> | null>([provider]);
  const run = vi.fn(async () => AsyncResult.success({ providers: [provider] }));
  const family = createProviderWorkspaceSnapshotRefreshAtomFamily({ providers: () => providers, refreshProviders: { label: "refresh", run }, retryWithoutCatalogDigest: true });
  const registry = AtomRegistry.make();
  const unmount = registry.mount(family({ environmentId: EnvironmentId.make("local"), instanceId: provider.instanceId, cwd: "/work" }));
  try {
    await vi.advanceTimersByTimeAsync(30_000);
    expect(run).toHaveBeenCalledTimes(3);
    registry.set(providers, [{ ...provider, catalogDigest: "new" }]);
    await vi.advanceTimersByTimeAsync(30_000);
    expect(run).toHaveBeenCalledTimes(6);
  } finally { unmount(); registry.dispose(); vi.useRealTimers(); }
});

it("retains stale commands while failed discovery schedules a retry", async () => {
  vi.useFakeTimers({ now: Date.parse("2026-01-01T00:10:00Z") });
  const provider = { instanceId: ProviderInstanceId.make("codex"), driver: ProviderDriverKind.make("codex"), enabled: true, installed: true, version: "1", status: "ready", auth: { status: "authenticated" }, checkedAt: "2026-01-01T00:00:00Z", models: [], slashCommands: [], skills: [], workspaceSnapshots: [{ cwd: "/work", checkedAt: "2026-01-01T00:00:00Z", slashCommands: [{ name: "review" }], skills: [] }] } satisfies ServerProvider;
  const providers = Atom.make<ReadonlyArray<ServerProvider> | null>([provider]);
  const run = vi.fn(async () => AsyncResult.failure<{ providers: ReadonlyArray<ServerProvider> }, string>(Cause.fail("offline")));
  const family = createProviderWorkspaceSnapshotRefreshAtomFamily({ providers: () => providers, refreshProviders: { label: "refresh", run }, retryWithoutCatalogDigest: true });
  const registry = AtomRegistry.make();
  const unmount = registry.mount(family({ environmentId: EnvironmentId.make("local"), instanceId: provider.instanceId, cwd: "/work" }));
  try {
    await vi.advanceTimersByTimeAsync(10_000);
    expect(run).toHaveBeenCalledTimes(2);
    expect(registry.get(providers)?.[0]?.workspaceSnapshots?.[0]?.slashCommands).toEqual([{name: "review"}]);
  } finally { unmount(); registry.dispose(); vi.useRealTimers(); }
});
