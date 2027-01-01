import { EventEmitter } from "node:events";
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { DesktopUpdates } from "./DesktopUpdates.ts";
import {
  installDesktopUpdaterIpc,
  type InstallDesktopUpdaterIpcOptions,
  type UpdaterIpcEvent,
  type UpdaterIpcMain,
} from "./DesktopUpdaterIpc.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";

class FakeIpcMain implements UpdaterIpcMain {
  readonly handlers = new Map<string, (event: UpdaterIpcEvent, ...args: unknown[]) => unknown>();

  handle(
    channel: string,
    listener: (event: UpdaterIpcEvent, ...args: unknown[]) => unknown,
  ): void {
    this.handlers.set(channel, listener);
  }

  removeHandler(channel: string): void {
    this.handlers.delete(channel);
  }

  async invoke(channel: string, event: UpdaterIpcEvent, ...args: unknown[]): Promise<unknown> {
    const handler = this.handlers.get(channel);
    if (handler === undefined) throw new Error(`No handler for ${channel}`);
    return handler(event, ...args);
  }
}

const trustedEvent: UpdaterIpcEvent = { sender: { trusted: true }, senderFrame: { top: true } };
const untrustedEvent: UpdaterIpcEvent = { sender: { trusted: false }, senderFrame: null };

function setup(
  options: Partial<Omit<InstallDesktopUpdaterIpcOptions, "ipcMain" | "updates" | "isTrustedInvoke">>,
  currentVersion = "1.0.0",
  trusted = (event: UpdaterIpcEvent) => event === trustedEvent,
) {
  const ipcMain = new FakeIpcMain();
  const feed = new FakeUpdateFeed();
  const updates = new DesktopUpdates({
    currentVersion, channel: options.buildDefaultChannel ?? "latest", updater: feed,
    storage: new FakeUpdateStorage(), runningWork: { count: () => 0, subscribe: () => () => undefined },
    askInstall: async () => "now", autoDownload: false,
  });
  const controller = installDesktopUpdaterIpc({
    ipcMain, updates, isTrustedInvoke: trusted,
    getBroadcastTargets: () => [], ...options,
  });
  const invoke = (channel: string, ...args: unknown[]) => ipcMain.invoke(channel, trustedEvent, ...args);
  return { ipcMain, feed, updates, controller, invoke };
}

describe("DesktopUpdaterIpc", () => {
  it("gives each menu result to a single live renderer or the native fallback", async (t) => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    let state = "", id = 0;
    const notice = { title: "Check", message: "Latest result", warning: false };
    const target = Object.assign(new EventEmitter(), {
      isDestroyed: () => state === "destroyed",
      isCrashed: () => state === "crashed",
      isLoadingMainFrame: () => state === "loading",
      send: (channel: string, payload: unknown) => {
        assert.equal(channel, IPC_CHANNELS.UPDATE_MENU);
        if (state === "send failed") throw new Error("closed");
        id++;
        assert.partialDeepStrictEqual(payload, { id, notice });
      },
    });
    const win = { webContents: target, isDestroyed: () => state === "closed", isVisible: () => state !== "hidden" } as unknown as Electron.BrowserWindow;
    const { controller, ipcMain } = setup({ getBroadcastTargets: () => state === "foreign" ? [] : [target] }, "1.0.0", () => true);
    t.after(() => controller.dispose());
    const claim = (sender: unknown, ticket: number, stage = "claim") => ipcMain.invoke(IPC_CHANNELS.UPDATE_MENU_SHOWN, { sender, senderFrame: {} }, ticket, stage);
    assert.equal(await controller.presentMenuResult(undefined, notice), false);
    for (state of ["closed", "hidden", "destroyed", "crashed", "loading", "foreign"]) {
      assert.equal(await controller.presentMenuResult(win, notice), false);
    }
    assert.equal(id, 0);
    state = "";
    for (const event of ["unresponsive", "render-process-gone", "did-navigate", "destroyed", "timeout"]) {
      const pending = controller.presentMenuResult(win, notice);
      if (event === "timeout") t.mock.timers.tick(2000);
      else {
        assert.equal(await claim(target, id), true);
        target.emit(event);
        assert.equal(await claim(target, id, "shown"), false);
      }
      assert.equal(await pending, false);
      assert.equal(await claim(target, id), false);
      assert.deepEqual(target.eventNames(), []);
    }
    const current = controller.presentMenuResult(win, notice);
    assert.equal(await claim({}, id), false);
    assert.equal(await claim(target, id - 1), false);
    assert.equal(await claim(target, id), true);
    assert.equal(await claim(target, id, "shown"), true);
    assert.equal(await current, true);
    assert.equal(await claim(target, id), false);
    state = "send failed";
    assert.equal(await controller.presentMenuResult(win, notice), false);
    assert.deepEqual(target.eventNames(), []);
  });

  it("rejects untrusted senders, invalid channels or policies, switching to dev, and removes handlers on dispose", async () => {
    const { ipcMain, updates, controller, invoke } = setup({ buildDefaultChannel: "latest" });
    updates.configure();

    for (const channel of [
      IPC_CHANNELS.UPDATE_MENU_SHOWN,
      IPC_CHANNELS.UPDATE_GET_STATE,
      IPC_CHANNELS.UPDATE_SET_CHANNEL,
      IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY,
      IPC_CHANNELS.UPDATE_CHECK,
      IPC_CHANNELS.UPDATE_DOWNLOAD,
      IPC_CHANNELS.UPDATE_INSTALL,
    ]) {
      await assert.rejects(ipcMain.invoke(channel, untrustedEvent, "latest"), /Untrusted IPC sender/);
    }

    for (const badChannel of ["beta", "", 123, null, undefined, { channel: "latest" }]) {
      await assert.rejects(invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, badChannel), /Invalid desktop update channel/);
    }
    for (const badPolicy of ["manual", "", 123, null, undefined]) {
      await assert.rejects(invoke(IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY, badPolicy), /Invalid desktop update install policy/);
    }
    await assert.rejects(
      invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, "dev"),
      /Cannot switch a release or nightly build to the dev update channel/,
    );

    controller.dispose();
    controller.dispose();
    assert.equal(ipcMain.handlers.size, 0);
  });

  it("passes a trusted workspace acknowledgement to the install record and refuses untrusted senders", async () => {
    const untrusted = { sender: { trusted: false }, senderFrame: { top: true } };
    let confirmations = 0;
    const { ipcMain, controller } = setup({
      confirmWorkspaceMounted: async () => {
        confirmations += 1;
        return true;
      },
    }, "1.1.0");
    assert.deepEqual(await ipcMain.invoke(IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE, trustedEvent), { confirmed: true });
    await assert.rejects(() => ipcMain.invoke(IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE, untrusted), /Untrusted IPC sender/);
    assert.equal(confirmations, 1);
    controller.dispose();
    assert.equal(ipcMain.handlers.has(IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE), false);
  });

  it("accepts the app-only answer and Restart host now from trusted senders only; only a true force forces", async () => {
    const untrusted: UpdaterIpcEvent = { sender: {}, senderFrame: {} };
    const forces: boolean[] = [];
    const { ipcMain, controller } = setup({
      restartHost: async (force) => { forces.push(force); return { kind: "replaced" }; },
    }, "1.1.0");
    const restart = (event: UpdaterIpcEvent, payload?: unknown) => ipcMain.invoke(IPC_CHANNELS.UPDATE_RESTART_HOST, event, payload);
    await assert.rejects(() => restart(untrusted, { force: true }), /Untrusted IPC sender/);
    for (const payload of [undefined, null, true, { force: 1 }, { force: "true" }, { force: true }]) await restart(trustedEvent, payload);
    assert.deepEqual(forces, [false, false, false, false, false, true]);
    // Outside the open question the app-only answer is a known mode that does nothing.
    const answer = await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trustedEvent, { mode: "ui-only" }) as { accepted: boolean };
    assert.equal(answer.accepted, false);
    await assert.rejects(() => ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trustedEvent, { mode: "keep-host" }), /invalid update install mode/);
    controller.dispose();
    assert.equal(ipcMain.handlers.has(IPC_CHANNELS.UPDATE_RESTART_HOST), false);
  });

  it("still dispatches an interactive install when refreshing host status fails", async (t) => {
    let refreshes = 0;
    const { invoke, updates, controller } = setup({
      beforeInstall: async () => {
        refreshes++;
        throw new Error("host unavailable");
      },
    });
    t.after(() => controller.dispose());
    const install = t.mock.method(updates, "install");
    await invoke(IPC_CHANNELS.UPDATE_INSTALL);
    assert.equal(refreshes, 1);
    assert.equal(install.mock.callCount(), 1);
    const expectedReady = { epoch: "stale", seq: 1, version: "2" };
    const reply = await invoke(IPC_CHANNELS.UPDATE_INSTALL, { expectedReady }) as { accepted: boolean };
    assert.equal(reply.accepted, false);
    assert.equal(install.mock.callCount(), 1);
  });

  it("answers to the open question never wait for a refresh, so a later cancel cannot be overtaken", async () => {
    const ipcMain = new FakeIpcMain();
    const event: UpdaterIpcEvent = { sender: {}, senderFrame: {} };
    const modes: unknown[] = [];
    const state = { status: "restarting_confirm_active" };
    const controller = installDesktopUpdaterIpc({
      ipcMain, isTrustedInvoke: () => true, getBroadcastTargets: () => [],
      beforeInstall: () => new Promise(() => {}),
      updates: { subscribe: () => () => {}, dispose: () => {}, install: async (request?: { mode?: string }) => { modes.push(request?.mode); return { accepted: true, completed: false, state }; } } as unknown as DesktopUpdates,
    });
    for (const mode of ["force", "ui-only", "when-work-finishes", "cancel"]) await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, event, { mode });
    assert.deepEqual(modes, ["force", "ui-only", "when-work-finishes", "cancel"]);
    controller.dispose();
  });
});
