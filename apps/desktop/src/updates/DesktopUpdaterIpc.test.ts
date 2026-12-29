import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { DesktopUpdates, type UpdateActionResult } from "./DesktopUpdates.ts";
import {
  installDesktopUpdaterIpc,
  type InstallDesktopUpdaterIpcOptions,
  type UpdaterBroadcastTarget,
  type UpdaterIpcEvent,
  type UpdaterIpcMain,
} from "./DesktopUpdaterIpc.ts";
import { FakeUpdateFeed } from "./FakeUpdateFeed.ts";
import { FakeUpdateStorage } from "./FakeUpdateStorage.ts";
import type { DesktopUpdateState } from "./updateMachine.ts";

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
) {
  const ipcMain = new FakeIpcMain();
  const feed = new FakeUpdateFeed();
  const updates = new DesktopUpdates({
    currentVersion, channel: options.buildDefaultChannel ?? "latest", updater: feed,
    storage: new FakeUpdateStorage(), runningWork: { count: () => 0, subscribe: () => () => undefined },
    askInstall: async () => "now", autoDownload: false,
  });
  const controller = installDesktopUpdaterIpc({
    ipcMain, updates, isTrustedInvoke: (event) => event === trustedEvent,
    getBroadcastTargets: () => [], ...options,
  });
  const invoke = (channel: string, ...args: unknown[]) => ipcMain.invoke(channel, trustedEvent, ...args);
  return { ipcMain, feed, updates, controller, invoke };
}

it("validates snooze requests and broadcasts them to all live windows", async () => {
  const events: unknown[][] = [[], []];
  const { ipcMain, controller, invoke } = setup({
    getBroadcastTargets: () => events.map((list) => ({
      isDestroyed: () => false,
      send: (channel, payload) => {
        if (channel === "goat2:update-ready-snooze-state") list.push(payload);
      },
    })),
  });
  const snooze = "goat2:update-ready-snooze";
  await assert.rejects(ipcMain.invoke(snooze, { sender: null, senderFrame: null }, "1"));
  assert.equal(await invoke(snooze, ""), null);
  assert.equal(await invoke(snooze, "x".repeat(129)), null);
  await invoke(snooze, "2");
  assert.equal(events[0]!.length, 1);
  assert.equal(events[1]!.length, 1);
  controller.dispose();
});

describe("DesktopUpdaterIpc", () => {
  it("routes trusted IPC calls, validates channels, broadcasts state to live targets, and disposes cleanly", async () => {
    const logs: string[] = [];
    const liveSent: Array<{ channel: string; status: string; percent: number | null }> = [];
    const destroyedSent: Array<{ channel: string; status: string }> = [];
    let targetDestroyed = false;
    const targets: UpdaterBroadcastTarget[] = [
      { isDestroyed: () => false, send: () => { throw new Error("window closing"); } },
      {
        isDestroyed: () => targetDestroyed,
        send: (channel, state) => liveSent.push({ channel, status: state.status, percent: state.downloadPercent }),
      },
      {
        isDestroyed: () => true,
        send: (channel, state) => destroyedSent.push({ channel, status: state.status }),
      },
    ];

    const persistedChannels: string[] = [];
    const persistedPolicies: string[] = [];
    let beforeInstallCalls = 0;
    let disposedCallbackCalled = false;

    const { ipcMain, updates, feed, controller, invoke } = setup({
      buildDefaultChannel: "latest",
      getBroadcastTargets: () => targets,
      beforeInstall: async () => { beforeInstallCalls += 1; },
      onChannelChanged: (channel) => { persistedChannels.push(channel); },
      onInstallPolicyChanged: (policy) => { persistedPolicies.push(policy); },
      onDispose: () => { disposedCallbackCalled = true; },
      log: (line) => logs.push(line),
    });
    updates.configure();

    for (const channel of [
      IPC_CHANNELS.UPDATE_GET_STATE,
      IPC_CHANNELS.UPDATE_SET_CHANNEL,
      IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY,
      IPC_CHANNELS.UPDATE_CHECK,
      IPC_CHANNELS.UPDATE_DOWNLOAD,
      IPC_CHANNELS.UPDATE_INSTALL,
    ]) {
      await assert.rejects(ipcMain.invoke(channel, untrustedEvent, "latest"), /Untrusted IPC sender/);
    }

    const initial = await invoke(IPC_CHANNELS.UPDATE_GET_STATE) as DesktopUpdateState;
    assert.equal(initial.status, "idle");
    assert.equal(initial.channel, "latest");

    // Rejects invalid channel payloads strictly
    for (const badChannel of ["beta", "", 123, null, undefined, { channel: "latest" }]) {
      await assert.rejects(invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, badChannel), /Invalid desktop update channel/);
    }

    // Rejects invalid install policy payloads strictly
    for (const badPolicy of ["manual", "", 123, null, undefined]) {
      await assert.rejects(invoke(IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY, badPolicy), /Invalid desktop update install policy/);
    }

    const onQuitState = await invoke(IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY, "install-on-quit") as DesktopUpdateState;
    assert.equal(onQuitState.installPolicy, "install-on-quit");
    assert.deepEqual(persistedPolicies, ["install-on-quit"]);

    feed.check = async () => feed.emit("update-not-available");
    await invoke(IPC_CHANNELS.UPDATE_CHECK);
    feed.check = async () => { throw new Error("network unreachable"); };
    await invoke(IPC_CHANNELS.UPDATE_CHECK);
    feed.check = async () => {
      const version = feed.channel === "nightly" ? "1.1.0-nightly.20261201.1" : "1.1.0";
      feed.emit("update-available", { version, releaseNotes: "- first\n- second" });
    };
    feed.download = async () => {
      feed.emit("download-progress", { percent: 45 });
      feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
    };
    const checkRes = await invoke(IPC_CHANNELS.UPDATE_CHECK) as { checked: boolean; state: DesktopUpdateState };
    assert.equal(checkRes.checked, true);
    assert.equal(checkRes.state.status, "available");

    assert.deepEqual(checkRes.state.releaseNotes[0]?.items, ["second", "first"]);
    const dlRes = await invoke(IPC_CHANNELS.UPDATE_DOWNLOAD) as UpdateActionResult;
    assert.equal(dlRes.accepted, true);
    assert.equal(dlRes.completed, true);
    assert.equal(dlRes.state.status, "downloaded");

    assert.equal(dlRes.state.downloadedVersion, "1.1.0");
    const installRes = await invoke(IPC_CHANNELS.UPDATE_INSTALL) as UpdateActionResult;
    assert.equal(beforeInstallCalls, 1);
    assert.equal(installRes.accepted, true);
    assert.equal(installRes.completed, true);
    assert.ok(feed.calls.includes("install"));

    const nightlyState = await invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, "nightly") as DesktopUpdateState;
    assert.equal(nightlyState.channel, "nightly");
    assert.deepEqual(persistedChannels, ["nightly"]);

    for (const status of ["checking", "up-to-date", "error", "available", "downloading", "downloaded"]) {
      assert.ok(liveSent.some((event) => event.status === status), status);
    }
    assert.ok(liveSent.some((event) => event.status === "downloading" && event.percent === 45));
    assert.ok(logs.some((line) => line.includes("failed to broadcast update state")));
    assert.ok(liveSent.every((entry) => entry.channel === IPC_CHANNELS.UPDATE_STATE));
    assert.deepEqual(destroyedSent, []);

    // Non-Dev build refuses switching to "dev"
    await assert.rejects(
      invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, "dev"),
      /Cannot switch a release or nightly build to the dev update channel/,
    );

    // syncTarget delivers the current state snapshot to a newly loaded renderer
    const syncedStates: DesktopUpdateState[] = [];
    controller.syncTarget({
      isDestroyed: () => false,
      send: (_channel, state) => syncedStates.push(state),
    });
    assert.equal(syncedStates.length, 1);
    assert.equal(syncedStates[0]?.channel, "nightly");

    // syncTarget skips destroyed targets silently
    const destroyedSync: DesktopUpdateState[] = [];
    controller.syncTarget({
      isDestroyed: () => true,
      send: (_channel, state) => destroyedSync.push(state),
    });
    assert.equal(destroyedSync.length, 0);

    // Destroyed target is skipped on subsequent updates
    targetDestroyed = true;
    const countBeforeDestroy = liveSent.length;
    await invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, "latest");
    assert.equal(liveSent.length, countBeforeDestroy);

    // Dispose removes all handlers, makes syncTarget a no-op, and cleans up idempotently
    controller.dispose();
    controller.dispose();
    controller.syncTarget({
      isDestroyed: () => false,
      send: (_channel, state) => syncedStates.push(state),
    });
    assert.equal(syncedStates.length, 1);
    assert.equal(disposedCallbackCalled, true);
    assert.equal(ipcMain.handlers.size, 0);
  });

  it("locks Dev and Nightly builds to their own channels", async () => {
    const dev = setup({ buildDefaultChannel: "dev" }, "1.0.0-dev.1");
    for (const channel of ["latest", "nightly"]) {
      await assert.rejects(dev.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, channel), /Cannot change the desktop update channel in a Dev build/);
    }
    const same = await dev.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, "dev") as DesktopUpdateState;
    assert.equal(same.channel, "dev");
    assert.equal(same.status, "disabled");
    assert.deepEqual(dev.feed.calls, []);
    dev.controller.dispose();

    const nightly = setup({ buildDefaultChannel: "nightly", channelLocked: true }, "0.0.2100");
    for (const channel of ["latest", "dev"]) {
      await assert.rejects(
        nightly.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, channel),
        /Cannot (change the desktop update channel in a Nightly build|switch a release or nightly build to the dev)/,
      );
    }
    assert.deepEqual(nightly.feed.calls, []);
    nightly.controller.dispose();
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
