import { expect, it } from "vitest";
import { demoProviderEntries, FakeProviders } from "./fakeProviders.ts";

const at = "2026-11-29T00:00:00Z";

it("does not echo an unknown instance in maintenance errors", () => {
  const providers = new FakeProviders(demoProviderEntries(at));
  for (const type of ["update_provider", "cancel_provider_update", "restart_provider_sessions"]) {
    const outcome = providers.run({ type, instanceId: "SENTINEL_SECRET" });
    expect(outcome?.ok).toBe(false);
    expect(JSON.stringify(outcome)).not.toContain("SENTINEL_SECRET");
  }
});

it("restarts only idle sessions on outdated programs", () => {
  const entry = demoProviderEntries(at)[0]!;
  entry.runningPrograms = [
    { path: "/old-mixed", threads: 3, idleThreads: 2, current: false },
    { path: "/old-idle", threads: 2, idleThreads: 2, current: false },
    { path: "/current", threads: 2, idleThreads: 1, current: true },
  ];
  const providers = new FakeProviders([entry]);
  expect(providers.run({ type: "restart_provider_sessions", instanceId: entry.instanceId })?.ok).toBe(true);
  expect(providers.entries[0]!.runningPrograms).toEqual([
    { path: "/old-mixed", threads: 1, idleThreads: 0, current: false },
    { path: "/current", threads: 2, idleThreads: 1, current: true },
  ]);
});
