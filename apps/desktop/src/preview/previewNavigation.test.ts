// P3-S: the busy-page probe (previewNavigation.ts, v1 leaveBusyPage) never ends a page's script once the caller's
// deadline has passed.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { makeNavigationProbe } from "./previewNavigation.ts";

const hungPage = () => {
  const sent: string[] = [];
  const debuggee = {
    sendCommand: (method: string) => {
      sent.push(method);
      // The page never answers the probe.
      return method === "Runtime.evaluate" ? new Promise<never>(() => undefined) : Promise.resolve({});
    },
  } as unknown as Pick<Electron.Debugger, "sendCommand">;
  return { sent, probe: makeNavigationProbe(debuggee) };
};

test("a hung page's script is ended only while the caller may still act", async () => {
  const late = hungPage();
  await late.probe.beforeNavigation(() => true, () => false);
  assert.deepEqual(late.sent, ["Runtime.evaluate"], "past the deadline the page is left alone");
  const inTime = hungPage();
  await inTime.probe.beforeNavigation(() => true, () => true);
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(inTime.sent, ["Runtime.evaluate", "Runtime.terminateExecution"]);
});
