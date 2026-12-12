import { expect, it } from "vitest";
import { terminalScrollbackSuspendDue, WEB_TERMINAL_IDLE_SUSPEND_MS } from "./terminalIdleSuspend.ts";

it("suspends a viewport hidden for a minute with no terminal activity in its thread since, never a shown one", () => {
  const hidden = 1_000_000;
  expect(WEB_TERMINAL_IDLE_SUSPEND_MS).toBe(60_000);
  expect(terminalScrollbackSuspendDue(hidden + 120_000, null, null)).toBe(false);
  expect(terminalScrollbackSuspendDue(hidden + 59_999, hidden, null)).toBe(false);
  expect(terminalScrollbackSuspendDue(hidden + 60_000, hidden, null)).toBe(true);
  // Output or a keystroke after it was hidden restarts the minute, as output restarts the host's idle time.
  expect(terminalScrollbackSuspendDue(hidden + 60_000, hidden, hidden + 30_000)).toBe(false);
  expect(terminalScrollbackSuspendDue(hidden + 90_000, hidden, hidden + 30_000)).toBe(true);
  // Activity from before it was hidden does not hold it.
  expect(terminalScrollbackSuspendDue(hidden + 60_000, hidden, hidden - 5_000)).toBe(true);
});
