import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createTrustedInvoke } from "./appWindowTrust.ts";

function fakeWindow(url = "goat2://app/popout/thread/t-1") {
  const mainFrame = { url, parent: null };
  const contents = { isDestroyed: () => false, mainFrame };
  const win = { isDestroyed: () => false, webContents: contents };
  return { win, contents, mainFrame };
}
const cast = <T>(value: unknown) => value as T;

describe("trusted app window senders", () => {
  it("trusts the top frame of the main window and of a thread popout on the app's origin, nothing else", () => {
    const main = fakeWindow("goat2://app/");
    const popout = fakeWindow();
    const guide = fakeWindow();
    const popouts = new Set<unknown>([popout.win]);
    const trusted = createTrustedInvoke({
      windowOf: (contents) => cast([main, popout, guide].find((entry) => cast(entry.contents) === contents)?.win ?? null),
      isAppWindow: (win) => cast(win) === main.win || popouts.has(win),
      isAppUrl: (url) => url?.startsWith("goat2://app/") === true,
    });
    const event = (entry: ReturnType<typeof fakeWindow>, frame: unknown = entry.mainFrame) =>
      cast<Parameters<typeof trusted>[0]>({ sender: entry.contents, senderFrame: frame });

    assert.equal(trusted(event(main)), true);
    assert.equal(trusted(event(popout)), true, "a thread popout reaches the trusted bridges (secret capture, dock back)");
    assert.equal(trusted(event(guide)), false, "a window that is no app window is refused");
    assert.equal(trusted(event(popout, { url: "goat2://app/", parent: popout.mainFrame })), false, "a subframe is refused");
    popout.mainFrame.url = "https://example.com/";
    assert.equal(trusted(event(popout)), false, "a page off the app's origin is refused");
    popouts.clear();
    popout.mainFrame.url = "goat2://app/popout/thread/t-1";
    assert.equal(trusted(event(popout)), false, "a closed popout is no longer trusted");
  });
});
