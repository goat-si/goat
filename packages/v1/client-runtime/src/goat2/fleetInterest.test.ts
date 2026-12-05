import { expect, it } from "@effect/vitest";
import { EnvironmentId } from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import type { ClientFrame } from "./frames.ts";
import { Goat2PenConnectionTarget } from "../connection/model.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import {
  FleetInterestSession,
  holdMobileMachineInterest,
  selectMobileFleetMachine,
  setMobileFleetHidden,
} from "./fleetInterest.ts";

it("subscribes to fleet and elevates online remote machines", async () => {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Machine",
    connectionId: "pen",
    nodeId: "local",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  let fleetSub = "";
  const machines = [
    { status: { machine: { nodeId: "machine", name: "Local" }, state: "online" } },
    { status: { machine: { nodeId: "remote", name: "Remote" }, state: "online" } },
    { status: { machine: { nodeId: "remote2", name: "Remote 2" }, state: "online" } },
  ];
  const events = Effect.runSync(Queue.unbounded<ClientFrame>());
  const makeHost = () =>
    makeHostDouble({
      onSend: (frame, { push }) => {
        if (frame.type === "subscribe_fleet")
          push({ type: "fleet", subId: frame.subId, snapshot: { machines: [...machines] } });
        if (frame.type === "subscribe_fleet") fleetSub = frame.subId;
        if (frame.type === "set_machine_interest" || frame.type === "open_machine")
          Queue.offerUnsafe(events, frame);
      },
    });
  const host = makeHost();
  const run = (host: ReturnType<typeof makeHost>, exercise: boolean) =>
    Effect.scoped(
      Effect.gen(function* () {
        const session = yield* makeGoat2RpcSession(
          {
            environmentId: target.environmentId,
            label: target.label,
            target,
            httpBaseUrl: "http://pen.invalid",
            socketUrl: "ws://pen.invalid/ws",
            httpAuthorization: null,
          },
          host.socket,
          { subscribeProvidersOnConnect: false },
        );
        yield* session.ready;
        yield* Queue.take(events);
        yield* Queue.take(events);
        if (exercise) {
          host.push({ type: "fleet", subId: fleetSub, snapshot: { machines } });
          selectMobileFleetMachine({ environmentId: "machine", nodeId: "remote" });
          yield* Queue.take(events);
          yield* Queue.take(events);
          setMobileFleetHidden(true);
          yield* Queue.take(events);
          yield* Queue.take(events);
          setMobileFleetHidden(false);
          yield* Queue.take(events);
          yield* Queue.take(events);
        } else {
          yield* Queue.take(events);
        }
      }),
    );
  await Effect.runPromise(run(host, true));
  expect(host.sent.filter((frame) => frame.type === "set_machine_interest")).toMatchObject([
    { machine: { nodeId: "remote" }, level: "visible" },
    { machine: { nodeId: "remote2" }, level: "visible" },
    { machine: { nodeId: "remote" }, level: "focus" },
    { machine: { nodeId: "remote" }, level: "summary" },
    { machine: { nodeId: "remote2" }, level: "summary" },
    { machine: { nodeId: "remote" }, level: "focus" },
    { machine: { nodeId: "remote2" }, level: "visible" },
  ]);
  expect(host.sent.filter((frame) => frame.type === "open_machine")).toHaveLength(1);
  const reconnected = makeHost();
  await Effect.runPromise(run(reconnected, false));
  expect(reconnected.sent.filter((frame) => frame.type === "set_machine_interest")).toMatchObject([
    { machine: { nodeId: "remote" }, level: "focus" },
    { machine: { nodeId: "remote2" }, level: "visible" },
  ]);
  selectMobileFleetMachine(null);
});

it("folds visible and selected holds, demotes in background, caps visible peers and restores on reconnect", () => {
  const frames: unknown[] = [];
  const sink = {
    openMachine: (machine: { nodeId: string; name: string }) =>
      frames.push(["open", machine.nodeId]),
    setMachineInterest: (machine: { nodeId: string; name: string }, level: string) =>
      frames.push([level, machine.nodeId]),
  };
  const peers = Array.from({ length: 10 }, (_, i) => ({
    status: { machine: { nodeId: `peer${i}`, name: `Peer ${i}` }, state: "online" as const },
  }));
  const first = new FleetInterestSession("machine", "machine", sink);
  first.update(peers);
  first.update(peers);
  expect(frames).toEqual(peers.slice(0, 8).map(({ status }) => ["visible", status.machine.nodeId]));
  selectMobileFleetMachine({ environmentId: "machine", nodeId: "peer1" });
  expect(frames.slice(-2)).toEqual([
    ["open", "peer1"],
    ["focus", "peer1"],
  ]);
  setMobileFleetHidden(true);
  expect(frames.slice(-8)).toEqual(
    peers.slice(0, 8).map(({ status }) => ["summary", status.machine.nodeId]),
  );
  setMobileFleetHidden(false);
  expect(frames.slice(-8)).toEqual([
    ["visible", "peer0"],
    ["focus", "peer1"],
    ...peers.slice(2, 8).map(({ status }) => ["visible", status.machine.nodeId]),
  ]);
  first.close();
  frames.length = 0;
  const second = new FleetInterestSession("machine", "machine", sink);
  second.update(peers);
  expect(frames.filter((frame) => Array.isArray(frame) && frame[0] === "focus")).toEqual([
    ["focus", "peer1"],
  ]);
  expect(frames.filter((frame) => Array.isArray(frame) && frame[0] === "open")).toEqual([
    ["open", "peer1"],
  ]);
  second.close();
  selectMobileFleetMachine(null);
});

it("keeps a remote machine visible while its fleet state flaps online/offline", () => {
  const sent: string[] = [];
  const session = new FleetInterestSession("flap-env", "local", {
    openMachine: (machine) => sent.push(`${machine.nodeId}:open`),
    setMachineInterest: (machine, level) => sent.push(`${machine.nodeId}:${level}`),
  });
  const fleet = (state: "online" | "offline") =>
    [
      { status: { machine: { nodeId: "local", name: "Local" }, state: "online" } },
      { status: { machine: { nodeId: "peer", name: "Peer" }, state } },
    ] as unknown as Parameters<FleetInterestSession["update"]>[0];
  session.update(fleet("online"));
  expect(sent).toContain("peer:visible");
  const before = sent.length;
  session.update(fleet("offline"));
  session.update(fleet("online"));
  session.update(fleet("offline"));
  // no demotion and no duplicate frames while the peer flaps
  expect(sent.slice(before)).toEqual([]);
  session.close();
});

it("holds a screen's machine through its environment's socket, again after a reconnect, and releases it", () => {
  const frames: string[] = [];
  const sink = (tag: string) => ({
    openMachine: (machine: { nodeId: string }) => void frames.push(`${tag} open ${machine.nodeId}`),
    setMachineInterest: (machine: { nodeId: string }, level: string) =>
      void frames.push(`${tag} ${level} ${machine.nodeId}`),
  });
  setMobileFleetHidden(false);
  const first = new FleetInterestSession("env-hub", "node-hub", sink("first"));
  const other = new FleetInterestSession("env-other", "node-other", sink("other"));
  const release = holdMobileMachineInterest("env-hub", { nodeId: "peer-c3", name: "cc-03" }, "visible", { open: true });
  expect(frames).toEqual(["first open peer-c3", "first visible peer-c3"]);
  // The socket closes and a new one opens while the card is still shown: the hold comes back on it.
  first.close();
  const second = new FleetInterestSession("env-hub", "node-hub", sink("second"));
  expect(frames.slice(2)).toEqual(["second open peer-c3", "second visible peer-c3"]);
  release();
  expect(frames.slice(4)).toEqual(["second summary peer-c3"]);
  release();
  expect(frames).toHaveLength(5);
  second.close();
  other.close();
});
