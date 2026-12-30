// @vitest-environment jsdom
// A goat2-host older than the installed app is never hidden: the Update dialog names both versions, what the
// replacement waits for, and restarts the host on request, asking first while work runs.
import { act } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DesktopHostCoreState, DesktopUpdateState, RestartHostResult } from "../env.d.ts";
import {
  type DialogFixture, setupDialog, desktopState, fleet, INSTALLED, settle,
} from "./__tests__/updateDialogFixtures.tsx";

let dialogFixture: DialogFixture;
beforeEach(() => {
  dialogFixture = setupDialog();
  return dialogFixture.cleanup;
});

function installBridge(initial: DesktopUpdateState) {
  const { bridge, push } = dialogFixture.installBridge(initial);
  const hostBridge = Object.assign(bridge, {
    restartHostCore: vi.fn(async (_force: boolean): Promise<RestartHostResult> => ({ kind: "replaced" })),
  });
  return { bridge: hostBridge, push };
}

const STALE: DesktopHostCoreState = {
  runningVersion: "v0.1.0-nightly.20261204.1", shippedVersion: "v" + INSTALLED, replaceQueued: true, busyThreads: 2,
};
const query = (selector: string) => document.querySelector<HTMLElement>(selector);
const text = (selector: string) => query(selector)?.textContent ?? null;
const click = async (selector: string) => {
  const el = query(selector);
  if (!el) throw new Error("expected " + selector);
  await act(async () => { el.click(); });
  await settle();
};

describe("the stale host core notice", () => {
  it("names both versions, the runs it waits for and the restart", async () => {
    installBridge(desktopState({ hostCore: STALE }));
    await dialogFixture.openDesktop(fleet());
    expect(text("[data-host-core-notice] h3")).toBe("Host core restart required");
    expect(text("[data-host-core-versions]")).toBe("Host core: v0.1.0-nightly.20261204.1 → v" + INSTALLED);
    expect(text("[data-host-core-waits]")).toBe("It restarts by itself once 2 running tasks finish.");
    expect(text("[data-host-core-restart]")).toBe("Restart host now");
    expect(query('[data-fleet-tab="app_and_servers"]')?.getAttribute("aria-selected")).toBe("true");
  });

  it("follows the count and the queue, and goes once the host caught up", async () => {
    const { push } = installBridge(desktopState({ hostCore: STALE }));
    await dialogFixture.openDesktop(fleet());
    push(desktopState({ hostCore: { ...STALE, busyThreads: 1 } }));
    expect(text("[data-host-core-waits]")).toBe("It restarts by itself once 1 running task finishes.");
    push(desktopState({ hostCore: { ...STALE, busyThreads: null } }));
    expect(text("[data-host-core-waits]")).toBe("It restarts by itself once no work is running.");
    push(desktopState({ hostCore: { ...STALE, replaceQueued: false } }));
    expect(text("[data-host-core-waits]")).toContain("does not restart by itself");
    push(desktopState({ hostCore: null }));
    expect(query("[data-host-core-notice]")).toBeNull();
  });

  it("asks before it stops running work, and only the confirmed answer forces", async () => {
    const { bridge } = installBridge(desktopState({ hostCore: STALE }));
    await dialogFixture.openDesktop(fleet());
    await click("[data-host-core-restart]");
    expect(bridge.restartHostCore).not.toHaveBeenCalled();
    expect(query("[data-host-core-confirm]")?.textContent).toContain("2 running tasks will stop");
    await click("[data-host-core-confirm-cancel]");
    expect(bridge.restartHostCore).not.toHaveBeenCalled();
    await click("[data-host-core-restart]");
    await click("[data-host-core-confirm-restart]");
    expect(bridge.restartHostCore.mock.calls).toEqual([[true]]);
  });

  it("restarts an idle host at once, and asks when work began meanwhile", async () => {
    const { bridge } = installBridge(desktopState({ hostCore: { ...STALE, busyThreads: 0 } }));
    bridge.restartHostCore.mockResolvedValueOnce({ kind: "busy", busyThreads: 1 });
    await dialogFixture.openDesktop(fleet());
    await click("[data-host-core-restart]");
    expect(bridge.restartHostCore.mock.calls).toEqual([[false]]);
    expect(query("[data-host-core-confirm]")?.textContent).toContain("1 running task will stop");
    await click("[data-host-core-confirm-restart]");
    expect(bridge.restartHostCore.mock.calls).toEqual([[false], [true]]);
  });

  it("asks when the running work is unknown", async () => {
    const { bridge } = installBridge(desktopState({ hostCore: { ...STALE, busyThreads: null } }));
    await dialogFixture.openDesktop(fleet());
    await click("[data-host-core-restart]");
    expect(bridge.restartHostCore).not.toHaveBeenCalled();
    expect(query("[data-host-core-confirm]")?.textContent).toContain("Work may still be running");
  });

  it("says why a host could not be restarted, and offers it again", async () => {
    const { bridge } = installBridge(desktopState({ hostCore: { ...STALE, busyThreads: 0 } }));
    bridge.restartHostCore.mockResolvedValueOnce({ kind: "refused", reason: "another GOAT 2 app started it." });
    await dialogFixture.openDesktop(fleet());
    await click("[data-host-core-restart]");
    expect(text("[data-host-core-refused]")).toBe("The host core was not restarted: another GOAT 2 app started it.");
    expect(query("[data-host-core-restart]")?.hasAttribute("disabled")).toBe(false);
  });

  it("shows nothing while app and host match", async () => {
    installBridge(desktopState());
    await dialogFixture.openDesktop(fleet());
    expect(query("[data-host-core-notice]")).toBeNull();
  });
});
