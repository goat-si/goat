// @vitest-environment jsdom
// What the Update dialog says about OpenCodex Children that a sync left out (P1-03.1): each one is named with why, and
// one whose answer never came says the sync may have run there.
import { act } from "react";
import { beforeEach, describe, expect, it } from "vitest";
import {
  type DialogFixture, setupDialog, studioCheck,
} from "./__tests__/updateDialogFixtures.tsx";

let dialogFixture: DialogFixture;
beforeEach(() => {
  dialogFixture = setupDialog();
  return dialogFixture.cleanup;
});

describe("OpenCodex sync in the Update dialog", () => {
  it("names each Child it left out and why, and one whose answer never came", async () => {
    const transport = await dialogFixture.openWith(studioCheck());
    act(() => { document.querySelector<HTMLButtonElement>('[data-fleet-tab="runtimes"]')?.click(); });
    act(() => { document.querySelector<HTMLButtonElement>("[data-opencodex-sync-btn]")?.click(); });
    act(() => {
      transport.reply("opencodex_sync", {
        opencodexSync: {
          homeHost: "macstudio", syncedHosts: ["macstudio"], modelsLoaded: 14,
          failedHosts: [
            {
              host: "elsewhere", role: "child", linkMismatch: "other_link",
              error: "it is not on this Home's link any more (other_link); nothing was changed there",
            },
          ],
          deferredHosts: [
            { host: "cc-04", reason: "busy", busyThreads: 2 },
            { host: "laptop", reason: "not_fenced" },
            { host: "old-box", reason: "opencodex_too_old" },
            { host: "new-box", reason: "a_reason_from_a_newer_host" },
          ],
          unknownHosts: [{ host: "cc-05", cause: "timed_out" }],
        },
      });
    });
    await act(async () => { await Promise.resolve(); await Promise.resolve(); });

    // The summary counts the failure; each Child left out is named with why.
    expect(document.querySelector('[data-opencodex-sync-status="partial"]')?.textContent).toBe(
      "Loaded 14 models, but 1 host failed to sync.",
    );
    const line = (attr: string, value: string) =>
      document.querySelector('[data-opencodex-sync-' + attr + '="' + value + '"]')?.textContent;
    expect(line("deferred", "busy")).toBe("cc-04 was not synced: threads are working there. Sync again when it is idle.");
    expect(line("deferred", "not_fenced")).toBe(
      "laptop was not synced: GOAT cannot pause its work over Pen. Sync it by hand while nothing works there; a sync ends running turns.",
    );
    expect(line("deferred", "opencodex_too_old")).toBe(
      "old-box was not synced: update OpenCodex on it to 2.93.0 or later first.",
    );
    expect(line("deferred", "a_reason_from_a_newer_host")).toBe("new-box was not synced: a_reason_from_a_newer_host");
    expect(line("failed", "other_link")).toBe(
      "elsewhere was not synced: it is not on this Home's link any more (other_link); nothing was changed there",
    );
    expect(line("unknown", "timed_out")).toBe(
      "cc-05 did not answer, so the sync may have run there. Check it before you sync again.",
    );
  });
});
