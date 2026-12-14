import assert from "node:assert/strict";
import { test } from "node:test";
import { classifyIncomingDeepLink } from "./deepLinks.ts";
import { openLaunchArguments, revealReturnedWindow } from "./oauthReturn.ts";

test("second-instance and cold launch scan whole arguments without decoding embedded flags", () => {
  const received: string[] = [];
  const open = (raw: string) => {
    const link = classifyIncomingDeepLink(raw, "goat2-nightly://app/");
    if (link) received.push(link.kind);
    return link !== null;
  };
  assert.ok(openLaunchArguments(["app.exe", "--url=goat2-nightly://app/inbox", "--", '"GOAT2-NIGHTLY://open/"', "--flag"], open));
  assert.ok(openLaunchArguments(["app", "goat2-nightly://oauth/callback?state=x&handoff=a%2Bb", "--flag"], open));
  assert.deepEqual(received, ["focus", "oauth_callback"]);
});

for (const platform of ["win32", "linux", "darwin"] as const) {
  test(platform + " restores hidden and minimized windows without loading a page or pinning the window", () => {
    for (const minimized of [true, false]) {
      const events: string[] = [];
      const win = {
        isDestroyed: () => false, isMinimized: () => minimized, restore: () => events.push("restore"),
        show: () => events.push("show"), moveTop: () => events.push("move"), focus: () => events.push("focus"),
      };
      revealReturnedWindow(win, platform, () => events.push("steal"));
      assert.deepEqual(events, [...(minimized ? ["restore"] : []), ...(platform === "darwin" ? ["steal"] : []),
        "show", ...(platform === "win32" ? ["move"] : []), "focus"]);
    }
  });
}
