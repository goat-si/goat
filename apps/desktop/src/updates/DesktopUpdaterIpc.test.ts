import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { DesktopUpdates, type RunningWorkPort } from "./DesktopUpdates.ts";
import {
  installDesktopUpdaterIpc,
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

class FakeWork implements RunningWorkPort {
  value = 0;
  count(): number {
    return this.value;
  }
  subscribe(): () => void {
    return () => undefined;
  }
}

it("validates snooze requests and broadcasts them to all live windows", async () => {
  const ipcMain = new FakeIpcMain();
  const updates = new DesktopUpdates({ currentVersion: "1", channel: "latest", updater: new FakeUpdateFeed(), storage: new FakeUpdateStorage(), runningWork: new FakeWork(), askInstall: async () => "now", autoDownload: false });
  const trusted = { sender: {}, senderFrame: {} };
  const events: unknown[][] = [[], []];
  const controller = installDesktopUpdaterIpc({ ipcMain, updates, isTrustedInvoke: (event) => event === trusted, getBroadcastTargets: () => events.map((list) => ({ isDestroyed: () => false, send: (channel, payload) => { if (channel === "goat2:update-ready-snooze-state") list.push(payload); } })) });
  await assert.rejects(ipcMain.invoke("goat2:update-ready-snooze", { sender: null, senderFrame: null }, "1"));
  assert.equal(await ipcMain.invoke("goat2:update-ready-snooze", trusted, ""), null);
  assert.equal(await ipcMain.invoke("goat2:update-ready-snooze", trusted, "x".repeat(129)), null);
  await ipcMain.invoke("goat2:update-ready-snooze", trusted, "2");
  assert.equal(events[0]!.length, 1);
  assert.equal(events[1]!.length, 1);
  controller.dispose();
});

describe("DesktopUpdaterIpc", () => {
  it("routes trusted IPC calls, validates channels, broadcasts state to live targets, and disposes cleanly", async () => {
    const ipcMain = new FakeIpcMain();
    const feed = new FakeUpdateFeed();
    const storage = new FakeUpdateStorage();
    const work = new FakeWork();
    const updates = new DesktopUpdates({
      currentVersion: "1.0.0",
      channel: "latest",
      updater: feed,
      storage,
      runningWork: work,
      askInstall: async () => "now",
      autoDownload: false,
    });
    updates.configure();

    feed.check = async () => {
      if (feed.channel === "nightly") {
        feed.emit("update-available", { version: "1.1.0-nightly.20261201.1" });
      } else {
        feed.emit("update-available", { version: "1.1.0", releaseNotes: "- fix: ipc" });
      }
    };
    feed.download = async () => {
      feed.emit("download-progress", { percent: 60 });
      feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
    };

    const liveSent: Array<{ channel: string; status: string }> = [];
    const destroyedSent: Array<{ channel: string; status: string }> = [];
    let targetDestroyed = false;
    const targets: UpdaterBroadcastTarget[] = [
      {
        isDestroyed: () => targetDestroyed,
        send: (channel, state) => liveSent.push({ channel, status: state.status }),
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

    const trustedEvent: UpdaterIpcEvent = { sender: { trusted: true }, senderFrame: { top: true } };
    const untrustedEvent: UpdaterIpcEvent = { sender: { trusted: false }, senderFrame: null };

    const controller = installDesktopUpdaterIpc({
      ipcMain,
      updates,
      buildDefaultChannel: "latest",
      isTrustedInvoke: (event) => event === trustedEvent,
      getBroadcastTargets: () => targets,
      beforeInstall: async () => {
        beforeInstallCalls += 1;
      },
      onChannelChanged: async (channel) => {
        persistedChannels.push(channel);
      },
      onInstallPolicyChanged: async (policy) => {
        persistedPolicies.push(policy);
      },
      onDispose: () => {
        disposedCallbackCalled = true;
      },
    });

    // Rejects untrusted senders across EVERY channel
    for (const channel of [
      IPC_CHANNELS.UPDATE_GET_STATE,
      IPC_CHANNELS.UPDATE_SET_CHANNEL,
      IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY,
      IPC_CHANNELS.UPDATE_CHECK,
      IPC_CHANNELS.UPDATE_DOWNLOAD,
      IPC_CHANNELS.UPDATE_INSTALL,
    ]) {
      await assert.rejects(
        () => ipcMain.invoke(channel, untrustedEvent, "latest"),
        /Untrusted IPC sender/,
      );
    }

    // Initial state
    const initial = (await ipcMain.invoke(
      IPC_CHANNELS.UPDATE_GET_STATE,
      trustedEvent,
    )) as DesktopUpdateState;
    assert.equal(initial.status, "idle");
    assert.equal(initial.channel, "latest");

    // Rejects invalid channel payloads strictly
    for (const badChannel of ["beta", "", 123, null, undefined, { channel: "latest" }]) {
      await assert.rejects(
        () => ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, trustedEvent, badChannel),
        /Invalid desktop update channel/,
      );
    }

    // Rejects invalid install policy payloads strictly
    for (const badPolicy of ["manual", "", 123, null, undefined]) {
      await assert.rejects(
        () => ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY, trustedEvent, badPolicy),
        /Invalid desktop update install policy/,
      );
    }

    // Valid install policy updates state and persists preference
    const onQuitState = (await ipcMain.invoke(
      IPC_CHANNELS.UPDATE_SET_INSTALL_POLICY,
      trustedEvent,
      "install-on-quit",
    )) as DesktopUpdateState;
    assert.equal(onQuitState.installPolicy, "install-on-quit");
    assert.deepEqual(persistedPolicies, ["install-on-quit"]);

    // Check -> Download -> Install flow
    const checkRes = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent)) as {
      checked: boolean;
      state: DesktopUpdateState;
    };
    assert.equal(checkRes.checked, true);
    assert.equal(checkRes.state.status, "available");

    const dlRes = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_DOWNLOAD, trustedEvent)) as {
      accepted: boolean;
      completed: boolean;
      state: DesktopUpdateState;
    };
    assert.equal(dlRes.accepted, true);
    assert.equal(dlRes.completed, true);
    assert.equal(dlRes.state.status, "downloaded");

    const installRes = (await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trustedEvent)) as {
      accepted: boolean;
      completed: boolean;
      state: DesktopUpdateState;
    };
    assert.equal(beforeInstallCalls, 1);
    assert.equal(installRes.accepted, true);
    assert.equal(installRes.completed, true);
    assert.ok(feed.calls.includes("install"));

    // Valid setChannel switches channel and persists preference
    const nightlyState = (await ipcMain.invoke(
      IPC_CHANNELS.UPDATE_SET_CHANNEL,
      trustedEvent,
      "nightly",
    )) as DesktopUpdateState;
    assert.equal(nightlyState.channel, "nightly");
    assert.deepEqual(persistedChannels, ["nightly"]);

    // Broadcast went only to live target, never destroyed target
    assert.ok(liveSent.length > 0);
    assert.ok(liveSent.every((entry) => entry.channel === IPC_CHANNELS.UPDATE_STATE));
    assert.deepEqual(destroyedSent, []);

    // Non-Dev build refuses switching to "dev"
    await assert.rejects(
      () => ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, trustedEvent, "dev"),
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
    await ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, trustedEvent, "latest");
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

  it("broadcasts every lifecycle transition (checking, up-to-date, available, downloading, downloaded, error) and isolates failing targets", async () => {
    const ipcMain = new FakeIpcMain();
    const feed = new FakeUpdateFeed();
    const updates = new DesktopUpdates({
      currentVersion: "1.0.0",
      channel: "latest",
      updater: feed,
      storage: new FakeUpdateStorage(),
      runningWork: new FakeWork(),
      askInstall: async () => "now",
      autoDownload: false,
    });
    updates.configure();

    const statuses: string[] = [];
    const logs: string[] = [];
    const trustedEvent: UpdaterIpcEvent = { sender: { trusted: true }, senderFrame: { top: true } };
    const controller = installDesktopUpdaterIpc({
      ipcMain,
      updates,
      buildDefaultChannel: "latest",
      isTrustedInvoke: (event) => event === trustedEvent,
      getBroadcastTargets: () => [
        {
          isDestroyed: () => false,
          send: () => {
            throw new Error("window closing");
          },
        },
        {
          isDestroyed: () => false,
          send: (_channel, state) => statuses.push(state.status),
        },
      ],
      log: (line) => logs.push(line),
    });

    // checking -> up-to-date
    feed.check = async () => feed.emit("update-not-available");
    await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent);

    // checking -> error
    feed.check = async () => {
      throw new Error("network unreachable");
    };
    await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent);

    // checking -> available -> downloading -> downloaded
    feed.check = async () => feed.emit("update-available", { version: "1.1.0", releaseNotes: "- fix: status" });
    feed.download = async () => {
      feed.emit("download-progress", { percent: 50 });
      feed.emit("update-downloaded", { version: "1.1.0", downloadedFile: "/update.zip" });
    };
    await ipcMain.invoke(IPC_CHANNELS.UPDATE_CHECK, trustedEvent);
    await ipcMain.invoke(IPC_CHANNELS.UPDATE_DOWNLOAD, trustedEvent);

    assert.ok(statuses.includes("checking"));
    assert.ok(statuses.includes("up-to-date"));
    assert.ok(statuses.includes("error"));
    assert.ok(statuses.includes("available"));
    assert.ok(statuses.includes("downloading"));
    assert.ok(statuses.includes("downloaded"));
    assert.ok(logs.some((line) => line.includes("failed to broadcast update state")));

    controller.dispose();
  });

  it("enforces Dev lock-in by refusing channel changes away from dev on Dev builds", async () => {
    const ipcMain = new FakeIpcMain();
    const feed = new FakeUpdateFeed();
    const updates = new DesktopUpdates({
      currentVersion: "1.0.0-dev.1",
      channel: "dev",
      updater: feed,
      storage: new FakeUpdateStorage(),
      runningWork: new FakeWork(),
      askInstall: async () => "now",
    });
    const trustedEvent: UpdaterIpcEvent = { sender: { trusted: true }, senderFrame: { top: true } };
    const controller = installDesktopUpdaterIpc({
      ipcMain,
      updates,
      buildDefaultChannel: "dev",
      isTrustedInvoke: (event) => event === trustedEvent,
      getBroadcastTargets: () => [],
    });

    await assert.rejects(
      () => ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, trustedEvent, "latest"),
      /Cannot change the desktop update channel in a Dev build/,
    );
    await assert.rejects(
      () => ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, trustedEvent, "nightly"),
      /Cannot change the desktop update channel in a Dev build/,
    );
    const same = (await ipcMain.invoke(
      IPC_CHANNELS.UPDATE_SET_CHANNEL,
      trustedEvent,
      "dev",
    )) as DesktopUpdateState;
    assert.equal(same.channel, "dev");
    assert.equal(same.status, "disabled");
    assert.deepEqual(feed.calls, []);
    controller.dispose();
  });

  it("keeps GOAT 2 (Nightly) on the nightly channel", async () => {
    const ipcMain = new FakeIpcMain();
    const feed = new FakeUpdateFeed();
    const updates = new DesktopUpdates({
      currentVersion: "0.0.2100",
      channel: "nightly",
      updater: feed,
      storage: new FakeUpdateStorage(),
      runningWork: new FakeWork(),
      askInstall: async () => "now",
    });
    const trustedEvent: UpdaterIpcEvent = { sender: { trusted: true }, senderFrame: { top: true } };
    const controller = installDesktopUpdaterIpc({
      ipcMain,
      updates,
      buildDefaultChannel: "nightly",
      channelLocked: true,
      isTrustedInvoke: (event) => event === trustedEvent,
      getBroadcastTargets: () => [],
    });
    for (const channel of ["latest", "dev"]) {
      await assert.rejects(
        () => ipcMain.invoke(IPC_CHANNELS.UPDATE_SET_CHANNEL, trustedEvent, channel),
        /Cannot (change the desktop update channel in a Nightly build|switch a release or nightly build to the dev)/,
      );
    }
    assert.deepEqual(feed.calls, []);
    controller.dispose();
  });

  // P1-04.3 item 3 (GOAT 1 #3992): the workspace acknowledges an applied update once it mounted, through trusted IPC only.
  it("passes a trusted workspace acknowledgement to the install record and refuses untrusted senders", async () => {
    const ipcMain = new FakeIpcMain();
    const updates = new DesktopUpdates({
      currentVersion: "1.1.0",
      channel: "latest",
      updater: new FakeUpdateFeed(),
      storage: new FakeUpdateStorage(),
      runningWork: new FakeWork(),
      askInstall: async () => "now",
    });
    const trustedEvent: UpdaterIpcEvent = { sender: { trusted: true }, senderFrame: { top: true } };
    const untrustedEvent: UpdaterIpcEvent = { sender: { trusted: false }, senderFrame: { top: true } };
    let confirmations = 0;
    const controller = installDesktopUpdaterIpc({
      ipcMain,
      updates,
      isTrustedInvoke: (event) => event === trustedEvent,
      getBroadcastTargets: () => [],
      confirmWorkspaceMounted: async () => {
        confirmations += 1;
        return true;
      },
    });
    assert.deepEqual(await ipcMain.invoke(IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE, trustedEvent), { confirmed: true });
    await assert.rejects(() => ipcMain.invoke(IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE, untrustedEvent), /Untrusted IPC sender/);
    assert.equal(confirmations, 1);
    controller.dispose();
    assert.equal(ipcMain.handlers.has(IPC_CHANNELS.UPDATE_CONFIRM_WORKSPACE), false);
  });

  it("accepts the app-only answer and Restart host now from trusted senders only; only a true force forces", async () => {
    const ipcMain = new FakeIpcMain();
    const updates = new DesktopUpdates({
      currentVersion: "1.1.0", channel: "latest", updater: new FakeUpdateFeed(), storage: new FakeUpdateStorage(),
      runningWork: new FakeWork(), askInstall: async () => "now",
    });
    const trusted: UpdaterIpcEvent = { sender: {}, senderFrame: {} };
    const untrusted: UpdaterIpcEvent = { sender: {}, senderFrame: {} };
    const forces: boolean[] = [];
    const controller = installDesktopUpdaterIpc({
      ipcMain, updates, isTrustedInvoke: (event) => event === trusted, getBroadcastTargets: () => [],
      restartHost: async (force) => { forces.push(force); return { kind: "replaced" }; },
    });
    const restart = (event: UpdaterIpcEvent, payload?: unknown) => ipcMain.invoke(IPC_CHANNELS.UPDATE_RESTART_HOST, event, payload);
    await assert.rejects(() => restart(untrusted, { force: true }), /Untrusted IPC sender/);
    for (const payload of [undefined, null, true, { force: 1 }, { force: "true" }, { force: true }]) await restart(trusted, payload);
    assert.deepEqual(forces, [false, false, false, false, false, true]);
    // Outside the open question the app-only answer is a known mode that does nothing.
    const answer = await ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trusted, { mode: "ui-only" }) as { accepted: boolean };
    assert.equal(answer.accepted, false);
    await assert.rejects(() => ipcMain.invoke(IPC_CHANNELS.UPDATE_INSTALL, trusted, { mode: "keep-host" }), /invalid update install mode/);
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
