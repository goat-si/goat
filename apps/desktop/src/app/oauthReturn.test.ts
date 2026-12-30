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

test("Windows argv accepts quoted or unquoted OAuth callbacks with trailing slash or bare hash and rejects extra paths or fragments", () => {
  const accepted: string[] = [];
  const open = (raw: string) => {
    const link = classifyIncomingDeepLink(raw, "goat2://app/");
    if (link?.kind === "oauth_callback") {
      accepted.push(link.url);
      return true;
    }
    return false;
  };
  assert.ok(openLaunchArguments(["GOAT 2.exe", "--", '"goat2://oauth/callback/?state=st_1&handoff=a%2Bb"', "--flag"], open));
  assert.ok(openLaunchArguments(["GOAT 2.exe", "--", "goat2://oauth/callback?state=st_2&handoff=hd_2#"], open));
  assert.ok(openLaunchArguments(["GOAT 2.exe", "--", '"GOAT2://OAUTH/callback/?state=st_3&handoff=hd_3#"'], open));
  assert.equal(openLaunchArguments(["GOAT 2.exe", "--", '"goat2://oauth/callback/extra?state=st_4&handoff=hd_4"'], open), false);
  assert.equal(openLaunchArguments(["GOAT 2.exe", "--", '"goat2://oauth/callback?state=st_5&handoff=hd_5#frag"'], open), false);
  assert.deepEqual(accepted, [
    "goat2://oauth/callback?state=st_1&handoff=a%2Bb",
    "goat2://oauth/callback?state=st_2&handoff=hd_2",
    "goat2://oauth/callback?state=st_3&handoff=hd_3",
  ]);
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
