import { afterEach, expect, it, vi } from "vitest";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { subscribeBotPanelFileOpens } from "./botPanelFileOpens.ts";

const stops: Array<() => void> = [];
afterEach(() => {
  for (const stop of stops.splice(0)) stop();
});

it("calls back when a chat link opens a file or folder in the bot thread's panel, and only then", () => {
  const onOpen = vi.fn();
  stops.push(subscribeBotPanelFileOpens("bot-thread-files", onOpen));
  const store = useRightPanelStore.getState();
  store.openFile(rightPanelThreadRef("bot-thread-files"), "/Users/me/Docs/GEHI084");
  expect(onOpen).toHaveBeenCalledTimes(1);
  store.openFile(rightPanelThreadRef("bot-thread-files"), "/Users/me/Docs/GEHI084/INDEX.md", 3);
  expect(onOpen).toHaveBeenCalledTimes(2);
  // Another thread's link, and a non-file tab of this thread, leave the bot's inspector alone.
  store.openFile(rightPanelThreadRef("other-thread-files"), "/tmp/a.md");
  store.open(rightPanelThreadRef("bot-thread-files"), "diff");
  expect(onOpen).toHaveBeenCalledTimes(2);
});

it("follows a remote bot through its machine-keyed panel id", () => {
  const onOpen = vi.fn();
  const keyed = threadKey("t1", { nodeId: "node-a" });
  stops.push(subscribeBotPanelFileOpens(keyed, onOpen));
  useRightPanelStore.getState().openFile(rightPanelThreadRef("t1"), "/srv/notes.md");
  expect(onOpen).not.toHaveBeenCalled();
  useRightPanelStore.getState().openFile(rightPanelThreadRef(keyed), "/srv/notes.md");
  expect(onOpen).toHaveBeenCalledTimes(1);
});
