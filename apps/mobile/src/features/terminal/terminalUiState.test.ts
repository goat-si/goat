import { EnvironmentId, ThreadId } from "@goat2/contracts";
import { afterEach, expect, it } from "vite-plus/test";

import {
  MAX_CACHED_TERMINAL_GRID_SIZES,
  cacheTerminalGridSize,
  getCachedTerminalGridSize,
  resetTerminalUiStateCaches,
  shouldShowFitTerminalPill,
} from "./terminalUiState";

const target = (terminalId: string) => ({
  environmentId: EnvironmentId.make("env"),
  threadId: ThreadId.make("thread"),
  terminalId,
});

afterEach(() => resetTerminalUiStateCaches());

it("keeps the grid of the terminals sized most recently, never one entry per terminal ever opened", () => {
  for (let index = 0; index < MAX_CACHED_TERMINAL_GRID_SIZES; index++) {
    cacheTerminalGridSize(target("term-" + index), { cols: 80 + index, rows: 24 });
  }
  // Sizing term-0 again makes it the most recent, so the next new terminal pushes out term-1.
  cacheTerminalGridSize(target("term-0"), { cols: 120.7, rows: 40.2 });
  cacheTerminalGridSize(target("term-new"), { cols: 100, rows: 30 });

  expect(getCachedTerminalGridSize(target("term-0"))).toEqual({ cols: 120, rows: 40 });
  expect(getCachedTerminalGridSize(target("term-1"))).toBeNull();
  expect(getCachedTerminalGridSize(target("term-2"))).toEqual({ cols: 82, rows: 24 });
  expect(getCachedTerminalGridSize(target("term-new"))).toEqual({ cols: 100, rows: 30 });
});

it("shows the fit pill when another viewer controls the PTY grid or host reports leads=false", () => {
  expect(
    shouldShowFitTerminalPill({
      sharedGrid: { cols: 140, rows: 42 },
      localGrid: { cols: 48, rows: 24 },
      canOperate: true,
      isRunning: true,
    }),
  ).toBe(true);

  expect(
    shouldShowFitTerminalPill({
      sharedGrid: { cols: 48, rows: 24 },
      localGrid: { cols: 48, rows: 24 },
      canOperate: true,
      isRunning: true,
    }),
  ).toBe(false);

  expect(
    shouldShowFitTerminalPill({
      sharedGrid: { cols: 48, rows: 24 },
      localGrid: { cols: 48, rows: 24 },
      leads: false,
      canOperate: true,
      isRunning: true,
    }),
  ).toBe(true);

  expect(
    shouldShowFitTerminalPill({
      sharedGrid: { cols: 140, rows: 42 },
      localGrid: { cols: 48, rows: 24 },
      canOperate: false,
      isRunning: true,
    }),
  ).toBe(false);

  expect(
    shouldShowFitTerminalPill({
      sharedGrid: { cols: 140, rows: 42 },
      localGrid: { cols: 48, rows: 24 },
      canOperate: true,
      isRunning: false,
    }),
  ).toBe(false);
});
