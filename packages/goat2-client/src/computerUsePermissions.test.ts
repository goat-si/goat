import type { ComputerUsePermissions, HostFrame } from "@goat2/contracts-rs";
import { describe, expect, it } from "vitest";
import {
  ComputerUseDriverInstallError,
  HostCapabilityFeed,
  canInstallComputerUseDriver,
  installComputerUseDriver,
  readComputerUsePermissions,
} from "./computerUsePermissions.ts";
import type { CommandResult } from "./wire.ts";

type HostStatus = Extract<HostFrame, { type: "host_status" }>;

const MAC_READY = {
  platform: "macos",
  state: "ready",
  accessibility: "granted",
  screenRecording: "granted",
  nextStep: null,
  panes: {
    accessibility: { url: "x-apple.systempreferences:a", name: "Accessibility" },
    screenRecording: { url: "x-apple.systempreferences:s", name: "Screen Recording" },
  },
  checkedAt: 1_700_000_000_000,
} as const;

const ok = (value: unknown, reqId = "r1"): CommandResult =>
  ({ type: "command_result", reqId, ok: true, value }) as unknown as CommandResult;

function reader(result: CommandResult) {
  const sent: unknown[] = [];
  const reports: Array<[string, { readonly reqId: string } | undefined]> = [];
  const run = (enabled = true) =>
    readComputerUsePermissions(
      enabled,
      async (body) => {
        sent.push(body);
        return result;
      },
      (message, detail) => reports.push([message, detail]),
    );
  return { run, sent, reports };
}

describe("readComputerUsePermissions", () => {
  it("sends nothing while the host does not advertise the capability", async () => {
    const r = reader(ok({ computerUsePermissions: MAC_READY }));
    expect(await r.run(false)).toBeNull();
    expect(r.sent).toEqual([]);
  });

  it("returns a well-formed reply and asks with the bare command", async () => {
    const r = reader(ok({ computerUsePermissions: MAC_READY }));
    expect(await r.run()).toEqual(MAC_READY);
    expect(r.sent).toEqual([{ type: "computer_use_permissions" }]);
    expect(r.reports).toEqual([]);
  });

  it("reports the first bad field with the reqId and never reads a malformed reply as granted", async () => {
    const noPane = { ...MAC_READY, panes: { screenRecording: MAC_READY.panes.screenRecording } };
    const r = reader(ok({ computerUsePermissions: noPane }, "req-9"));
    expect(await r.run()).toBeNull();
    expect(r.reports).toEqual([["Invalid computer-use permissions response: panes.accessibility", { reqId: "req-9" }]]);

    const badTime = reader(ok({ computerUsePermissions: { ...MAC_READY, checkedAt: -1 } }, ""));
    expect(await badTime.run()).toBeNull();
    expect(badTime.reports).toEqual([["Invalid computer-use permissions response: checkedAt", undefined]]);

    const nullReason = reader(ok({ computerUsePermissions: { ...MAC_READY, diagnosticReason: null } }));
    expect(await nullReason.run()).toBeNull();
    expect(nullReason.reports[0]?.[0]).toBe("Invalid computer-use permissions response: diagnosticReason");
  });

  it("accepts a Linux reply without panes but checks its preflight items", async () => {
    const linux = { ...MAC_READY, platform: "linux", panes: undefined, preflightItems: [{ id: "atspi", status: "ready", title: "AT-SPI", detail: "on" }] };
    expect(await reader(ok({ computerUsePermissions: linux })).run()).toEqual(linux);
    const bad = reader(ok({ computerUsePermissions: { ...linux, preflightItems: [{ id: "atspi" }] } }));
    expect(await bad.run()).toBeNull();
    expect(bad.reports[0]?.[0]).toBe("Invalid computer-use permissions response: preflightItems");
  });

  it("throws the host's message when the command is refused", async () => {
    const refused = { type: "command_result", reqId: "r", ok: false, error: { code: "unavailable", reason: "x", message: "helper gone", retryable: false } };
    await expect(reader(refused as unknown as CommandResult).run()).rejects.toThrow("helper gone");
  });
});

const status = (fields: Partial<HostStatus>): HostStatus => ({ type: "host_status", subId: "s1", ...fields }) as HostStatus;

describe("HostCapabilityFeed", () => {
  it("subscribes on open, maps host_status flags, turns an error into false and unsubscribes after the last watcher", () => {
    const sent: unknown[] = [];
    const feed = new HostCapabilityFeed((frame) => sent.push(frame), () => "s1");
    const seen: Array<boolean | null> = [];
    const apps: Array<boolean | null> = [];
    const turnEconomy: Array<boolean | null> = [];
    const stop = feed.watch((v) => seen.push(v));
    const stopApps = feed.watch((v) => apps.push(v), "computerUseApps");
    const stopTurnEconomy = feed.watch((v) => turnEconomy.push(v), "botTurnEconomy");
    expect(sent).toEqual([]);
    feed.onOpen();
    expect(sent).toEqual([{ type: "subscribe_host_status", subId: "s1" }]);
    expect(feed.onFrame(status({ computerUsePermissions: true, botTurnEconomy: true }))).toBe(true);
    expect(feed.onFrame({ ...status({ computerUsePermissions: true }), subId: "other" } as HostFrame)).toBe(false);
    expect(seen.at(-1)).toBe(true);
    expect(apps.at(-1)).toBe(false);
    expect(turnEconomy.at(-1)).toBe(true);
    feed.onFrame({ type: "error", subId: "s1", code: "x", reason: "y", message: "z", retryable: false } as unknown as HostFrame);
    expect(seen.at(-1)).toBe(false);
    expect(apps.at(-1)).toBeNull();
    expect(turnEconomy.at(-1)).toBeNull();
    stop();
    expect(sent).toHaveLength(1);
    stopApps();
    stopTurnEconomy();
    expect(sent.at(-1)).toEqual({ type: "unsubscribe", subId: "s1" });
  });

  it("requires each connected host to advertise support for multi-folder threads", () => {
    const feed = new HostCapabilityFeed(() => {}, () => "s1");
    const seen: Array<boolean | null> = [];
    const stop = feed.watch((v) => seen.push(v), "multiFolderThreads");
    feed.onOpen();
    feed.onFrame(status({}));
    expect(seen.at(-1)).toBe(false);
    feed.onFrame(status({ multiFolderThreads: true }));
    expect(seen.at(-1)).toBe(true);
    feed.onClosed();
    expect(seen.at(-1)).not.toBe(true);
    stop();
  });

  it("reads through a shared status feed, replays the latest value to a late watcher and resets after a reconnect", () => {
    let push: ((s: HostStatus | null, event?: "status" | "error" | "reset") => void) | null = null;
    let stopped = 0;
    const feed = new HostCapabilityFeed({
      watch(cb) {
        push = cb;
        cb(status({ forge: true, keybindings: true }));
        return () => void stopped++;
      },
    });
    const forge: Array<boolean | null> = [];
    const stopForge = feed.watch((v) => forge.push(v), "forge");
    expect(forge).toEqual([true]);
    const late: Array<boolean | null> = [];
    const stopLate = feed.watch((v) => late.push(v), "hostStatus");
    expect(late).toEqual([true]);
    push!(null, "reset");
    expect(forge.at(-1)).toBeNull();
    push!(null, "error");
    expect(late.at(-1)).toBeNull();
    stopForge();
    stopLate();
    expect(stopped).toBe(1);
  });
});

// Keeps the fixture honest against the generated contract.
export const _macReadyIsContract: ComputerUsePermissions = MAC_READY as unknown as ComputerUsePermissions;

describe("installComputerUseDriver", () => {
  const send = (result: CommandResult) => {
    const sent: Array<[unknown, string | undefined]> = [];
    const command = async (body: unknown, key?: string) => {
      sent.push([body, key]);
      return result;
    };
    return { command, sent };
  };

  it("asks this host, or the named machine, and returns the installed driver", async () => {
    const local = send(ok({ computerUseDriverInstall: { driverVersion: "0.73.1-goat.13", source: "installed" } }));
    await expect(installComputerUseDriver(local.command)).resolves.toEqual({ driverVersion: "0.73.1-goat.13", source: "installed" });
    expect(local.sent).toEqual([[{ type: "computer_use_install_driver" }, undefined]]);

    const remote = send(ok({ computerUseDriverInstall: { driverVersion: "0.73.1-goat.13", source: "verified_cache" } }));
    const machine = { nodeId: "node-b", name: "lidge" };
    await installComputerUseDriver(remote.command, { machine, clientRequestId: "k1" });
    expect(remote.sent).toEqual([[{ type: "computer_use_install_driver", machine }, "k1"]]);
  });

  it("throws the host's refusal with its reason, and rejects an unreadable answer", async () => {
    const refused = send({
      type: "command_result",
      reqId: "r1",
      ok: false,
      error: { code: "internal", reason: "computer_use_driver_install_failed", message: "Downloading failed.", retryable: true },
    } as unknown as CommandResult);
    const err = await installComputerUseDriver(refused.command).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ComputerUseDriverInstallError);
    expect((err as ComputerUseDriverInstallError).message).toBe("Downloading failed.");
    expect((err as ComputerUseDriverInstallError).reason).toBe("computer_use_driver_install_failed");
    expect((err as ComputerUseDriverInstallError).retryable).toBe(true);

    for (const value of [{}, { computerUseDriverInstall: null }, { computerUseDriverInstall: { driverVersion: "", source: "installed" } }]) {
      await expect(installComputerUseDriver(send(ok(value)).command)).rejects.toBeInstanceOf(ComputerUseDriverInstallError);
    }
  });

  it("offers the install only where the host says it can install one", () => {
    expect(canInstallComputerUseDriver({ ...MAC_READY, driverState: "not_installed" } as unknown as ComputerUsePermissions)).toBe(true);
    for (const driverState of ["installed", "missing", undefined]) {
      expect(canInstallComputerUseDriver({ ...MAC_READY, driverState } as unknown as ComputerUsePermissions)).toBe(false);
    }
    expect(canInstallComputerUseDriver(null)).toBe(false);
  });
});
