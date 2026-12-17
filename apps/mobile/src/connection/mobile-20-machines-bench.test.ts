import { describe, expect, it } from "@effect/vitest";
import { applyFleetSummaryFrame, createFleetSummaryState } from "@goat2/client";
import { FleetInterestSession } from "@goat2/client/fleet-interest";
import type { FleetMachine, FleetMachineSummary } from "@goat2/contracts-rs";
import * as Duration from "effect/Duration";
import { unansweredRequestCheckInterval } from "../../../../packages/client-runtime/src/connection/connectedLease.ts";
import { createPenLiveActivityBridge } from "../features/agent-awareness/penLiveActivityBridge";
import type { AgentActivityProps } from "../widgets/AgentActivity";
import {
  createSqliteSyncKvBackend,
  defaultHotShellKvStore,
  resetHotShellStoreForTests,
  type SyncSqliteDatabaseLike,
} from "../persistence/hot-shell-store";
import { FOREGROUND_WAKE_WATCH_INTERVAL_MS } from "./app-state-wakeups";
import { defaultCoalescedCursorStore, flushGoat2CursorPersistenceSync } from "./cursor-persistence";

function makeSummary(index: number, overrides: Partial<FleetMachineSummary> = {}): FleetMachineSummary {
  const nodeId = `node-${String(index).padStart(2, "0")}`;
  return {
    machine: {
      nodeId,
      name: `Remote Node ${index}`,
    },
    state: index < 15 ? "online" : "offline",
    running: index < 12 ? 1 : 0,
    waiting: 0,
    ...overrides,
  } as FleetMachineSummary;
}

describe("25-machine mixed fleet stress benchmark (Before/After quantitative suite)", () => {
  it("enforces 10x budgets for fleet delta structural sharing, brief-inactive interest suppression, watchdog cadence, live activity coalescing, and SQLite batch/cache", async () => {
    const N = 25;
    const initialSummaries: FleetMachineSummary[] = Array.from({ length: N }, (_, i) => makeSummary(i));

    // 1. Fleet delta projection churn: 100 single-machine deltas across 25 machines
    const fleetState = createFleetSummaryState();
    const first = applyFleetSummaryFrame(fleetState, {
      type: "fleet_summary",
      machines: initialSummaries,
    });
    expect(first).not.toBeNull();
    let prevMachines: ReadonlyArray<FleetMachine> = first?.machines ?? [];
    let freshMachineObjects = 0;
    let preservedIdentities = 0;
    const tFleet0 = performance.now();
    for (let tick = 0; tick < 100; tick++) {
      const targetIdx = tick % 15;
      const next = applyFleetSummaryFrame(fleetState, {
        type: "fleet_delta",
        updated: [
          makeSummary(targetIdx, {
            running: (tick % 3) + 1,
          }),
        ],
      });
      expect(next).not.toBeNull();
      const curr = next?.machines ?? [];
      for (let i = 0; i < curr.length; i++) {
        if (curr[i] === prevMachines[i]) preservedIdentities += 1;
        else freshMachineObjects += 1;
      }
      prevMachines = curr;
    }
    const fleetDeltaMs = Math.round((performance.now() - tFleet0) * 100) / 100;

    // 2. Fleet interest command storm on 3 brief inactive<->active bounces (platform.ts only hides on "background")
    let interestCommands = 0;
    let openCommands = 0;
    const interestSession = new FleetInterestSession("env-hub", "node-hub-00", {
      openMachine: () => {
        openCommands += 1;
      },
      setMachineInterest: () => {
        interestCommands += 1;
      },
    });
    interestSession.update(prevMachines);
    const initialConnectInterestCommands = interestCommands;
    interestCommands = 0;
    const applyPlatformAppState = (state: "active" | "inactive" | "background") => {
      if (state === "background") interestSession.setHidden(true);
      else if (state === "active") interestSession.setHidden(false);
    };
    for (let bounce = 0; bounce < 3; bounce++) {
      applyPlatformAppState("inactive");
      applyPlatformAppState("active");
    }
    const briefInactiveInterestCommands = interestCommands;
    interestSession.close();

    // 3. Watchdog timer wakeups/min: mobile 45s pingInterval (threaded into makeGoat2RpcSession) + 5s wake-watch
    const omittedWatchdogMs = Duration.toMillis(unansweredRequestCheckInterval(undefined));
    const mobileWatchdogMs = Duration.toMillis(unansweredRequestCheckInterval("45 seconds"));
    const omittedWakeupsPerMin = Math.round((60_000 / omittedWatchdogMs) * 10) / 10;
    const mobileWakeupsPerMin = Math.round((60_000 / mobileWatchdogMs) * 10) / 10;
    const wakeWatchPerMin = Math.round((60_000 / FOREGROUND_WAKE_WATCH_INTERVAL_MS) * 10) / 10;

    // 4. Live Activity coalesce bypass with 1 recently completed CC thread + 20 rapid progress ticks over 10s
    let nowMs = 1_000_000;
    let liveActivityNativeReads = 0;
    let liveActivityUpdates = 0;
    const fakeActivity = { id: "la-1" } as never;
    const timers: Array<{ fn: () => void; at: number; cancelled: boolean }> = [];
    const bridge = createPenLiveActivityBridge({
      now: () => nowMs,
      timers: {
        setTimeout: (fn, ms) => {
          const entry = { fn, at: nowMs + ms, cancelled: false };
          timers.push(entry);
          return entry;
        },
        clearTimeout: (handle) => {
          (handle as { cancelled: boolean }).cancelled = true;
        },
      },
      isSupported: () => true,
      isEnabled: () => true,
      isLowPowerMode: () => false,
      getActivities: () => {
        liveActivityNativeReads += 1;
        return [fakeActivity];
      },
      dismissEnded: () => {},
      startActivity: () => fakeActivity,
      updateActivity: async () => {
        liveActivityUpdates += 1;
      },
      endActivity: async () => {},
    });
    const makeActivitySnapshot = (step: number): AgentActivityProps => ({
      title: `Running ${step}`,
      subtitle: "12 active",
      activeCount: 12,
      updatedAt: "2026-12-17T09:00:00.000Z",
      activities: [
        {
          environmentId: "env-hub",
          threadId: "thr-completed-1",
          projectTitle: "goat",
          threadTitle: "Finished remote job",
          modelTitle: "ModelA",
          phase: "completed",
          status: "Completed",
          updatedAt: "2026-12-17T09:00:00.000Z",
          deepLink: "goat://t/1",
        },
        {
          environmentId: "env-hub",
          threadId: "thr-running-2",
          projectTitle: "goat",
          threadTitle: `Streaming step ${step}`,
          modelTitle: "ModelA",
          phase: "running",
          status: `Tool ${step}`,
          updatedAt: "2026-12-17T09:00:00.000Z",
          deepLink: "goat://t/2",
        },
      ],
    });
    await bridge.publish(makeActivitySnapshot(0));
    liveActivityNativeReads = 0;
    liveActivityUpdates = 0;
    for (let step = 1; step <= 20; step++) {
      nowMs += 500;
      await bridge.publish(makeActivitySnapshot(step));
      for (const t of timers) {
        if (!t.cancelled && t.at <= nowMs) {
          t.cancelled = true;
          t.fn();
        }
      }
    }
    await bridge.flush();
    bridge.dispose();

    // 5. Production defaultHotShellKvStore + defaultCoalescedCursorStore sync flush + warm reads for 25 machines
    const kvRows = new Map<string, string>();
    let sqliteSelects = 0;
    let sqliteRunSyncs = 0;
    const mockDb: SyncSqliteDatabaseLike = {
      execSync: () => {},
      getFirstSync: (_sql: string, ...params: ReadonlyArray<unknown>) => {
        sqliteSelects += 1;
        const key = String(params[0] ?? "");
        const value = kvRows.get(key);
        return (value === undefined ? null : { value }) as never;
      },
      runSync: (sql: string, ...params: ReadonlyArray<unknown>) => {
        sqliteRunSyncs += 1;
        if (sql.startsWith("INSERT INTO hot_shell_kv")) {
          for (let i = 0; i + 2 < params.length; i += 3) {
            kvRows.set(String(params[i]), String(params[i + 1]));
          }
        } else if (sql.startsWith("DELETE FROM hot_shell_kv WHERE key =")) {
          kvRows.delete(String(params[0]));
        } else if (sql.startsWith("DELETE FROM hot_shell_kv WHERE key IN")) {
          for (const p of params) kvRows.delete(String(p));
        } else if (sql === "DELETE FROM hot_shell_kv") {
          kvRows.clear();
        }
      },
    };
    resetHotShellStoreForTests(createSqliteSyncKvBackend(mockDb), { durable: true });
    let syncFlushStatements = 0;
    let warmReadSelects = 0;
    try {
      sqliteSelects = 0;
      sqliteRunSyncs = 0;
      for (let i = 0; i < N; i++) {
        defaultCoalescedCursorStore.setString(
          `goat2:shell-cursor:env-${i}`,
          JSON.stringify({ epoch: "e1", cardSeq: 100 + i }),
        );
      }
      flushGoat2CursorPersistenceSync();
      syncFlushStatements = sqliteRunSyncs;
      for (let i = 0; i < N; i++) {
        defaultHotShellKvStore.getStringSync(`goat2:shell-cursor:env-${i}`);
        defaultHotShellKvStore.getStringSync(`goat2:shell-cursor:env-${i}`);
      }
      warmReadSelects = sqliteSelects;
    } finally {
      resetHotShellStoreForTests();
    }

    const report = {
      fleetDelta: {
        ticks: 100,
        machines: N,
        freshMachineObjects,
        preservedIdentities,
        fleetDeltaMs,
      },
      fleetInterest: {
        initialConnectInterestCommands,
        openCommands,
        briefInactiveInterestCommands,
      },
      timers: {
        omittedWatchdogMs,
        omittedWakeupsPerMin,
        mobileWatchdogMs,
        mobileWakeupsPerMin,
        foregroundWakeWatchIntervalMs: FOREGROUND_WAKE_WATCH_INTERVAL_MS,
        wakeWatchPerMin,
      },
      liveActivity: {
        ticksOver10s: 20,
        liveActivityNativeReads,
        liveActivityUpdates,
      },
      sqlite: {
        dirtyMachinesFlushed: N,
        syncFlushStatements,
        warmReadSelects,
      },
    };
    console.log("BENCH_25_MACHINES_AFTER=" + JSON.stringify(report));

    // Wave 1 10x quantitative regression gates (Before -> After):
    // 1. Fleet delta: 2,500 fresh objects -> 100 (25x reduction, 96% identity reuse)
    expect(freshMachineObjects).toBeLessThanOrEqual(100);
    expect(preservedIdentities).toBeGreaterThanOrEqual(2400);
    // 2. Brief inactive bounces: 90 commands -> 0
    expect(briefInactiveInterestCommands).toBe(0);
    // 3. Mobile watchdog & wake-watch: 17.1 + 30 = 47.1/min -> 1.9 + 12 = 13.9/min
    expect(mobileWakeupsPerMin).toBeLessThanOrEqual(2);
    expect(wakeWatchPerMin).toBeLessThanOrEqual(12);
    // 4. Live Activity with completed row + 20 ticks over 10s: 40 reads / 20 updates -> <= 5 / <= 5
    expect(liveActivityNativeReads).toBeLessThanOrEqual(5);
    expect(liveActivityUpdates).toBeLessThanOrEqual(5);
    // 5. SQLite sync flush (25 dirty keys) & warm reads (50 reads): 25 / 50 -> 1 / 0
    expect(syncFlushStatements).toBe(1);
    expect(warmReadSelects).toBe(0);
  });
});
