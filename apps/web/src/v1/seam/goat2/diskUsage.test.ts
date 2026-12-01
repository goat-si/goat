import { afterEach, expect, it } from "vitest";
import { AtomRegistry } from "effect/reactivity";
import type { HostStatus } from "../../../host/hostStatus";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { diskPressureAtom, installDiskUsagePort, mapDiskPressure, scanStorage } from "./diskUsage";

const status = (level: string): HostStatus => ({
  type: "host_status", subId: "test",
  pressure: { level: "ok", since: "2026-12-01T00:00:00Z", reasons: [], loadPerCore: null, eventLoopDelayMs: null },
  disk: { level, since: "2026-12-01T00:00:00Z", availableBytes: 20, totalBytes: 100 },
  admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
});
afterEach(() => installDiskUsagePort(null));
it.each([["ok", "ok"], ["warning", "elevated"], ["elevated", "elevated"], ["critical", "critical"]])("maps host %s to v1 %s", (input, expected) => {
  expect(mapDiskPressure(status(input))).toMatchObject({ level: expected, availableBytes: 20, totalBytes: 100 });
});
it("keeps the reading unknown until the host supplies it and clears it on disconnect", () => {
  const registry = AtomRegistry.make();
  const atom = diskPressureAtom(GOAT2_ENVIRONMENT_ID);
  const stop = registry.subscribe(atom, () => {});
  expect(registry.get(atom)).toMatchObject({ _tag: "Success", value: null });
  let emit: ((value: HostStatus | null) => void) | undefined;
  installDiskUsagePort({ watch: (cb) => { emit = cb; return () => { emit = undefined; }; } });
  emit?.(status("critical"));
  expect(registry.get(atom)).toMatchObject({ _tag: "Success", value: { level: "critical" } });
  emit?.(null);
  expect(registry.get(atom)).toMatchObject({ _tag: "Success", value: null });
  stop(); registry.dispose();
});
it("refuses a storage scan rather than returning a fabricated report", async () => {
  const registry = AtomRegistry.make();
  expect(registry.get(scanStorage.permissionAtom(GOAT2_ENVIRONMENT_ID))).toBe(false);
  expect((await scanStorage.run(registry, { environmentId: GOAT2_ENVIRONMENT_ID, input: { rescan: true } }))._tag).toBe("Failure");
  registry.dispose();
});
it("replays a reading when a port was installed before the atom was observed", () => {
  installDiskUsagePort({ watch: (cb) => { cb(status("critical")); return () => {}; } });
  const registry = AtomRegistry.make();
  const atom = diskPressureAtom(GOAT2_ENVIRONMENT_ID);
  const stop = registry.subscribe(atom, () => {});
  expect(registry.get(atom)).toMatchObject({ _tag: "Success", value: { level: "critical" } });
  stop(); registry.dispose();
});

it("treats a disk value this client cannot read as unknown instead of throwing", () => {
  const bad = { ...status("ok"), disk: { level: "ok", since: "2026-12-01T00:00:00Z", availableBytes: "lots", totalBytes: 100 } } as unknown as HostStatus;
  expect(() => mapDiskPressure(bad)).not.toThrow();
  expect(mapDiskPressure(bad)).toBeNull();
});
