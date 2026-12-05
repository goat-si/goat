import { scopeThreadRef } from "@goat/client-runtime/environment";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import { describe, expect, it } from "vite-plus/test";

import { encodeRemoteMachineThreadId } from "../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";
import { resolveMobileThreadLink } from "./mobileThreadLinks";

// Device bug (ScreenRecording 19-24-48_1): a [title](goat-thread://v1/thr_38a707d8) link to a thread on cc-03 opened
// as a missing local thread on the MacBook ("Syncing…", then "New thread"): the phone holds that thread under its
// machine-scoped id, which the raw link id never matched.
const env = EnvironmentId.make("macbook");
const raw = ThreadId.make("thr_38a707d8");
const cc03 = "node-cc-03";
const cc08 = "node-cc-08";
const remote = (nodeId: string, threadId: string = raw) =>
  scopeThreadRef(env, ThreadId.make(encodeRemoteMachineThreadId(nodeId, threadId)));
const local = (threadId: string) => scopeThreadRef(env, ThreadId.make(threadId));
const coordinator = "thr_coordinator";
const onCc03 = encodeRemoteMachineThreadId(cc03, "thr_parent");

describe("resolveMobileThreadLink", () => {
  it("opens a link to a thread relayed from another machine on that machine", () => {
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: raw,
        contextThreadId: coordinator,
        refs: [local(coordinator), remote(cc03)],
      }),
    ).toEqual({ kind: "thread", ref: remote(cc03), held: true, machineNodeId: cc03 });
  });

  it("opens a link inside a thread on cc-03 on cc-03, even when another machine has the same id", () => {
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: raw,
        contextThreadId: onCc03,
        refs: [remote(cc08), remote(cc03), remote(cc03, "thr_parent")],
      }),
    ).toEqual({ kind: "thread", ref: remote(cc03), held: true, machineNodeId: cc03 });
    // A child the phone holds no card for yet still opens on its parent's machine.
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: raw,
        contextThreadId: onCc03,
        refs: [remote(cc03, "thr_parent")],
      }),
    ).toEqual({ kind: "thread", ref: remote(cc03), held: false, machineNodeId: cc03 });
  });

  it("does not guess when two other machines hold the id", () => {
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: raw,
        contextThreadId: coordinator,
        refs: [remote(cc03), remote(cc08)],
      }),
    ).toEqual({ kind: "ambiguous" });
    // The turn that started it names the machine, which settles it.
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: raw,
        contextThreadId: coordinator,
        refs: [remote(cc03), remote(cc08)],
        placeTurnThread: (threadId) =>
          threadId === raw ? { kind: "placed", threadId: encodeRemoteMachineThreadId(cc08, raw) } : null,
      }),
    ).toEqual({ kind: "thread", ref: remote(cc08), held: true, machineNodeId: cc08 });
  });

  it("keeps a thread of this machine first when the link is read here", () => {
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: raw,
        contextThreadId: coordinator,
        refs: [remote(cc03), local(raw)],
      }),
    ).toEqual({ kind: "thread", ref: local(raw), held: true, machineNodeId: null });
  });

  it("opens an unheld thread on the machine the turn that started it names", () => {
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: raw,
        contextThreadId: coordinator,
        refs: [local(coordinator)],
        placeTurnThread: () => ({ kind: "placed", threadId: encodeRemoteMachineThreadId(cc03, raw) }),
      }),
    ).toEqual({ kind: "thread", ref: remote(cc03), held: false, machineNodeId: cc03 });
    // Nothing names a machine: the link's own environment, as before.
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: raw,
        contextThreadId: coordinator,
        refs: [],
        placeTurnThread: () => null,
      }),
    ).toEqual({ kind: "thread", ref: local(raw), held: false, machineNodeId: null });
  });

  it("opens nothing when the turns name a machine this app can't settle on", () => {
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: raw,
        contextThreadId: coordinator,
        refs: [],
        placeTurnThread: () => ({ kind: "unresolved" }),
      }),
    ).toEqual({ kind: "unplaced" });
    // A held thread still opens.
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: raw,
        contextThreadId: coordinator,
        refs: [remote(cc03)],
        placeTurnThread: () => ({ kind: "unresolved" }),
      }),
    ).toEqual({ kind: "thread", ref: remote(cc03), held: true, machineNodeId: cc03 });
  });

  it("opens a link that already names a machine-scoped id as written", () => {
    const scoped = ThreadId.make(encodeRemoteMachineThreadId(cc08, raw));
    for (const refs of [[remote(cc08)], []]) {
      expect(
        resolveMobileThreadLink({ environmentId: env, threadId: scoped, contextThreadId: onCc03, refs }),
      ).toEqual({ kind: "thread", ref: remote(cc08), held: refs.length > 0, machineNodeId: cc08 });
    }
    // Percent-escaped, as some writers emit it.
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: ThreadId.make(scoped.replace(":", "%3A")),
        contextThreadId: onCc03,
        refs: [],
      }),
    ).toEqual({ kind: "thread", ref: remote(cc08), held: false, machineNodeId: cc08 });
  });

  it("matches a percent-escaped link id on another machine", () => {
    const escaped = ThreadId.make("thr%20space");
    expect(
      resolveMobileThreadLink({
        environmentId: env,
        threadId: escaped,
        contextThreadId: null,
        refs: [remote(cc03, "thr space")],
      }),
    ).toEqual({ kind: "thread", ref: remote(cc03, "thr space"), held: true, machineNodeId: cc03 });
  });
});
