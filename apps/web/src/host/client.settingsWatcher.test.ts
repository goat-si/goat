import { describe, expect, it, vi } from "vitest";
import { connectClient, ScriptedTransport } from "./__tests__/clientFixtures.ts";
import { defaultFakeHostSettings } from "./fakeHost.ts";

describe("settings watcher isolation", () => {
  it("reports a throwing watcher once and still delivers updates and refusals to later watchers", () => {
    const { transport, client } = connectClient(new ScriptedTransport());
    const error = new Error("watcher failed");
    const log = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      const stopFirst = client.watchSettings(() => { throw error; });
      const seen: unknown[] = [];
      const stopSecond = client.watchSettings((settings) => seen.push(settings));
      const sub = transport.firstFrame("subscribe_settings");
      const settings = defaultFakeHostSettings();
      transport.emit({ type: "settings", subId: sub.subId, settings });
      expect(seen.at(-1)).toEqual(settings);
      expect(log).toHaveBeenCalledTimes(1);
      expect(log).toHaveBeenLastCalledWith("Host settings watcher failed", error);
      transport.emit({ type: "error", subId: sub.subId, code: "not_available", message: "unavailable" });
      expect(seen.at(-1)).toBeNull();
      expect(log).toHaveBeenCalledTimes(2);
      expect(log).toHaveBeenLastCalledWith("Host settings watcher failed", error);
      stopFirst(); stopSecond();
    } finally {
      log.mockRestore();
    }
  });
});

