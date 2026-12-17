import { expect, it, vi } from "vite-plus/test";
import { DEFAULT_HOST_SETTINGS } from "@goat2/client";
import { getMobileExecutionSettings, getMobileFleetSnapshots, subscribeMobileFleetSnapshots } from "@goat2/client/fleet-interest";
import { Cause, Effect, Layer, Option, Stream, SubscriptionRef } from "effect";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as TestClock from "effect/testing/TestClock";
import {
  BotId, CommandId, MessageId, ThreadId, CHANNEL_GATEWAY_WS_METHODS as channels, EnvironmentId, ORCHESTRATION_V2_WS_METHODS as orchestration,
} from "@goat2/contracts";
import { startThreadTurn } from "@goat2/client-runtime/operations";
import { goatBotIngestInput } from "@goat2/client-runtime/state/channels";
import { EnvironmentSupervisor, Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { ClientCapabilities } from "@goat2/client-runtime/platform";
import * as Driver from "../../../../../packages/client-runtime/src/connection/driver";
import * as Resolver from "../../../../../packages/client-runtime/src/connection/resolver";
import { PEN_UPGRADE_SCHEDULE_MS } from "../../../../../packages/client-runtime/src/connection/connectedLease";
import { awaitState, makeHarness } from "../../../../../packages/client-runtime/src/connection/supervisorTestSupport";
import { makeHostDouble } from "../../../../../packages/client-runtime/src/goat2/testing/hostDouble";
import * as RpcHttp from "../../../../../packages/client-runtime/src/rpc/http";
import * as RpcSession from "../../../../../packages/client-runtime/src/rpc/session";
import { captureThreadPoolOwner, threadBotChat, expectedOwner, mobilePoolRoute, poolOwnerSnapshot, poolReadingsCurrent, routeStillLive, subscribePoolOwners } from "./mobilePoolOwner";
import { attachMobileProactiveSocket, hasActiveProactiveSocket } from "./proactiveClient";

vi.mock("../../lib/uuid", () => ({ uuidv4: () => "request" }));

const id = EnvironmentId.make("machine");
const target = new Goat2PenConnectionTarget({
  environmentId: id, label: "Machine", connectionId: "pen", nodeId: "transport",
  noisePub: "pub", relays: [], phoneKeyRef: "ref",
});
const entry = { environmentId: id, primary: false, connected: true, supportsChannelLedger: true };
const route = () => mobilePoolRoute([entry], entry);
const owner = (generation: string) => ({
  v: 1, phase: "ready", clusterId: "cluster", nodeId: id, generation,
  rosterRevision: "1", roster: { "a/goat": "mapped" },
});

// Only the transport is synthetic. Each dial gets the same tap as platform.ts.
// TestClock and a fixed random draw put the upgrade at the first scheduled delay.
const connect = (upgrade: "direct" | "relay", initial = true, denyCandidate = false, withMember = false) => Effect.gen(function* () {
  const hosts: ReturnType<typeof makeHostDouble>[] = [];
  const pathRead = Promise.withResolvers<void>();
  const driver = yield* Driver.make.pipe(Effect.provide(Layer.mergeAll(
    Layer.mock(Resolver.ConnectionResolver)({ prepare: () => Effect.die("unexpected lookup") }),
    Layer.mock(RpcSession.RpcSessionFactory)({ connect: () => Effect.die("unexpected legacy dial") }),
    Layer.succeed(ClientCapabilities.PrimaryEnvironmentAuth, { bearerToken: Effect.succeed(Option.none()) }),
    RpcHttp.layerRemoteHttpClient(() => Promise.reject(new Error("unexpected HTTP"))),
    Layer.succeed(ClientCapabilities.Goat2PenSocket, {
      open(machine, options) {
        const path = options?.preferDirect ? upgrade : "relay";
        const generation = options?.preferDirect ? "9" : "1";
        let requests = 0;
        const host = makeHostDouble({
          command: () => ({ type: "command_result", ok: true, value: { inputId: "accepted" } }),
          subscriptions: {
            subscribe_projects: [{ type: "projects", projects: [] }],
            subscribe_inbox: [{ type: "inbox", items: [] }],
            subscribe_cards: [
              { type: "bot_changed", bot: {
                botId: "mapped", role: "main", name: "Hub", purpose: "", sessionThreadId: "home",
                face: { shape: "circle", color: "gray", goat: true },
                defaultModelSelection: { instanceId: "codex", model: "test" },
              } },
              ...(withMember ? [{ type: "bot_changed" as const, bot: {
                botId: "member", role: "member" as const, name: "Member", purpose: "", sessionThreadId: "desk",
                chatTabs: [{ threadId: "tab" }], face: { shape: "circle", color: "gray", goat: true },
                defaultModelSelection: { instanceId: "codex", model: "test" },
              } }] : []),
              { type: "cards_caught_up", cursor: { epoch: "ep", cardSeq: 1 } },
            ],
            subscribe_fleet_summary: [{
              type: "fleet_summary", seq: 1, machines: [], alertCount: 0,
              homeNodeId: options?.preferDirect ? "lab" : "machine",
            }],
            subscribe_providers: [{ type: "providers", providers: [] }],
            subscribe_settings: [{
              type: "settings",
              settings: { ...DEFAULT_HOST_SETTINGS, defaultExecutionMachine: options?.preferDirect ? "hub" : "last" },
            }],
            subscribe_host_status: [],
          },
          onSend(frame, { push }) {
            if (frame.type !== "subscribe_host_status") return;
            requests++;
            if (requests === 3) {
              push({ type: "error", subId: frame.subId, code: "not_available", message: "No probe" });
            } else if (initial) {
              push({ type: "host_status", subId: frame.subId, poolOwner: owner(requests === 1 ? generation : "7") });
              if (options?.preferDirect && denyCandidate)
                push({ type: "error", subId: frame.subId, code: "permission_denied", message: "Denied" });
            }
          },
        });
        hosts.push(host);
        attachMobileProactiveSocket(host.socket, machine.environmentId, machine.nodeId);
        return Object.assign(host.socket, { penPath: async () => {
          if (options?.preferDirect) await pathRead.promise;
          return path;
        } });
      },
    }),
  )));
  const harness = yield* makeHarness({ random: 0.5 });
  const supervisor = yield* EnvironmentSupervisor.make(
    { target, profile: Option.none(), enabled: true }, { initiallyDesired: true },
  ).pipe(Effect.provideService(Driver.ConnectionDriver, driver), Effect.provide(harness.dependencies));
  yield* awaitState(supervisor.state, (state) => state.phase === "connected");
  yield* TestClock.adjust(1);
  const session = Option.getOrThrow(yield* SubscriptionRef.get(supervisor.session));
  const host = hosts[0]!;
  const statuses = () => host.sent.filter((frame) => frame.type === "subscribe_host_status");
  const subId = statuses()[0]!.subId;
  const refresh = (generation: string) => host.push({ type: "host_status", subId, poolOwner: owner(generation) });
  const deny = () => host.push({ type: "error", subId, code: "permission_denied", message: "Denied" });
  const race = Effect.gen(function* () {
    yield* TestClock.adjust(PEN_UPGRADE_SCHEDULE_MS[0]);
    expect(hosts).toHaveLength(2);
    expect(hosts[1]!.sent.some((f) => f.type === "subscribe_host_status")).toBe(true);
    const during = poolOwnerSnapshot();
    pathRead.resolve();
    if (upgrade === "direct") {
      yield* awaitState(supervisor.state, (state) => state.phase === "connected" && state.generation === 2);
    } else {
      yield* TestClock.adjust(1);
    }
    return during;
  });
  return { race, hosts, host, supervisor, session, statuses, subId, refresh, deny };
});

const routing = () => ({
  setting: getMobileExecutionSettings(id)?.value?.defaultExecutionMachine,
  home: getMobileFleetSnapshots().find((fleet) => fleet.environmentId === id)?.homeNodeId,
});

it("keeps the relay's settings and fleet live after discarding a second relay", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { race, host, hosts } = yield* connect("relay");
    expect(routing()).toEqual({ setting: "last", home: "machine" });
    const before = getMobileExecutionSettings(id);
    const fleet = getMobileFleetSnapshots();
    yield* race;
    expect(hosts[1]!.socket.readyState).toBe(3);
    expect(host.socket.readyState).toBe(1);
    expect(getMobileExecutionSettings(id)).toBe(before);
    expect(getMobileFleetSnapshots()).toBe(fleet);
    host.push({
      type: "settings", subId: host.sent.find((frame) => frame.type === "subscribe_settings")!.subId,
      settings: { ...DEFAULT_HOST_SETTINGS, defaultExecutionMachine: "hub" },
    });
    host.push({
      type: "fleet_delta", subId: host.sent.find((frame) => frame.type === "subscribe_fleet_summary")!.subId,
      seq: 2, homeNodeId: "studio",
    });
    yield* TestClock.adjust(1);
    expect(routing()).toEqual({ setting: "hub", home: "studio" });
  })).pipe(Effect.provide(TestClock.layer())));
});

it("publishes the direct socket's buffered settings and fleet together only on adoption", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { race, hosts, supervisor } = yield* connect("direct");
    const seen: ReturnType<typeof routing>[] = [];
    const stop = subscribeMobileFleetSnapshots(() => seen.push(routing()));
    try {
      yield* race;
      expect(hosts[0]!.socket.readyState).toBe(3);
      expect(seen).toEqual([{ setting: "hub", home: "lab" }]);
      yield* supervisor.disconnect;
      yield* TestClock.adjust(1);
      expect(getMobileExecutionSettings(id)).toBeUndefined();
      expect(getMobileFleetSnapshots()).toEqual([]);
    } finally {
      stop();
    }
  })).pipe(Effect.provide(TestClock.layer())));
});

it("keeps A through a losing relay upgrade and accepts its next generation", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { race, hosts, session, supervisor, refresh } = yield* connect("relay");
    expect(route()?.owner.generation).toBe("1");
    const before = poolOwnerSnapshot();
    const during = yield* race;
    expect(hosts[1]!.socket.readyState).toBe(3);
    expect(Option.getOrThrow(yield* SubscriptionRef.get(supervisor.session))).toBe(session);
    const after = poolOwnerSnapshot();
    refresh("2");
    expect(route()?.owner.generation).toBe("2");
    expect(during).toBe(before);
    expect(after).toBe(before);
    expect(poolReadingsCurrent(before, id, id)).toBe(false);

    // Open the bot on the surviving session using the refreshed mobile grant.
    const expectedPoolOwner = expectedOwner(route()!.owner);
    const { client } = session;
    yield* client[orchestration.subscribeShell]({}).pipe(Stream.runDrain, Effect.forkScoped);
    const list = yield* client[channels.listBots]({ expectedPoolOwner, includeDeleted: true });
    expect(list.bots.map((bot) => bot.botId)).toEqual(["mapped"]);
    const { bot } = yield* client[channels.getBotStatus]({ botId: BotId.make("mapped"), expectedPoolOwner });
    expect(bot?.threadId).toBe("home");
    yield* client[channels.ingest]({
      ...goatBotIngestInput({
        bot: bot!, text: "hello", clientMessageId: "client", receivedAt: "2026-12-15T00:00:00Z",
      }),
      expectedPoolOwner,
    });
    expect(hosts[0]!.sent.filter((f) => f.type === "send_input")).toEqual([
      expect.objectContaining({ threadId: "home", expectedPoolOwner }),
    ]);
    expect(hosts[1]!.sent.some((f) => f.type === "send_input")).toBe(false);
  })).pipe(Effect.provide(TestClock.layer())));
});

it("a one-shot probe cannot hide denial of the permanent subscription", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { session, statuses, deny, refresh } = yield* connect("relay");
    const grant = route()!;
    expect(grant.owner.generation).toBe("1");
    expect(statuses()).toHaveLength(1);
    yield* session.probe;
    expect(statuses()).toHaveLength(2);
    expect(route()?.owner.generation).toBe("1");
    yield* session.probe;
    expect(statuses()).toHaveLength(3);
    expect(routeStillLive(grant, id)).toBe(true);
    deny();
    expect(route()).toBeNull();
    expect(routeStillLive(grant, id)).toBe(false);
    refresh("3");
    expect(route()).toBeNull();
  })).pipe(Effect.provide(TestClock.layer())));
});

it("publishes an already answered direct replacement once and fences its close", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { race, hosts, supervisor, refresh } = yield* connect("direct");
    const seen: (string | undefined)[] = [];
    const stop = subscribePoolOwners(() => seen.push(route()?.owner.generation));
    try {
      refresh("1");
      const before = poolOwnerSnapshot();
      const during = yield* race;
      expect(during).toBe(before);
      expect((yield* SubscriptionRef.get(supervisor.state)).generation).toBe(2);
      expect(hosts[0]!.socket.readyState).toBe(3);
      expect(seen).toEqual(["9"]);
      expect(hasActiveProactiveSocket(id)).toBe(true);
      hosts[1]!.drop();
      expect(route()).toBeNull();
      expect(hasActiveProactiveSocket(id)).toBe(false);
    } finally {
      stop();
    }
  })).pipe(Effect.provide(TestClock.layer())));
});

it("waits on adoption without status and rejects unrelated answers before or after denial", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { deny, host, refresh, subId } = yield* connect("relay", false);
    expect(route()).toBeNull();
    host.push({ type: "host_status", subId: "another", poolOwner: owner("8") });
    expect(route()).toBeNull();
    refresh("2");
    const grant = route()!;
    expect(routeStillLive(grant, id)).toBe(true);
    host.push({ type: "error", subId: "another", code: "permission_denied", message: "Denied" });
    expect(routeStillLive(grant, id)).toBe(true);
    host.push({ type: "host_status", subId });
    expect(route()).toBeNull();
    refresh("3");
    expect(route()?.owner.generation).toBe("3");
    deny();
    host.push({ type: "host_status", subId: "another", poolOwner: owner("9") });
    expect(route()).toBeNull();
  })).pipe(Effect.provide(TestClock.layer())));
});

it("retires on disconnect even when a late status would reuse the same owner", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { supervisor, refresh } = yield* connect("relay");
    const grant = route()!;
    expect(routeStillLive(grant, id)).toBe(true);
    yield* supervisor.disconnect;
    yield* TestClock.adjust(1);
    expect(Option.isNone(yield* SubscriptionRef.get(supervisor.session))).toBe(true);
    refresh("1");
    expect(routeStillLive(grant, id)).toBe(false);
    expect(route()).toBeNull();
    expect(hasActiveProactiveSocket(id)).toBe(false);
  })).pipe(Effect.provide(TestClock.layer())));
});

it("does not publish a candidate's earlier grant after its stream was denied", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { race } = yield* connect("direct", true, true);
    const grant = route()!;
    const before = poolOwnerSnapshot();
    expect(yield* race).toBe(before);
    expect(route()).toBeNull();
    expect(routeStillLive(grant, id)).toBe(false);
  })).pipe(Effect.provide(TestClock.layer())));
});

it("does not treat an old roster as authorized after a conflicting same-generation refresh", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { host, subId } = yield* connect("relay");
    const grant = route()!;
    host.push({ type: "host_status", subId, poolOwner: { ...owner("1"), roster: { "a/goat": "new" } } });
    expect(routeStillLive(grant, id)).toBe(false);
  })).pipe(Effect.provide(TestClock.layer())));
});

it("preserves standalone offline selection across supervisor retirement", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { host, subId, supervisor } = yield* connect("relay", false);
    host.push({ type: "host_status", subId });
    expect(route()).toBeUndefined();
    yield* supervisor.disconnect;
    yield* TestClock.adjust(1);
    expect(Option.isNone(yield* SubscriptionRef.get(supervisor.session))).toBe(true);
    expect(route()).toBeUndefined();
  })).pipe(Effect.provide(TestClock.layer())));
});

it("requires the replacement's own grant even for the same owner and counters", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { hosts, race, refresh } = yield* connect("direct", false);
    refresh("4");
    const grant = route()!;
    const before = poolOwnerSnapshot();
    expect(poolReadingsCurrent(before, id, id)).toBe(true);
    expect(routeStillLive(grant, id)).toBe(true);
    yield* race;
    expect(route()).toBeNull();
    expect(routeStillLive(grant, id)).toBe(false);
    const next = hosts[1]!;
    const subscription = next.sent.find((f) => f.type === "subscribe_host_status")!;
    next.push({ type: "host_status", subId: subscription.subId, poolOwner: owner("4") });
    expect(route()?.owner.generation).toBe("4");
    expect(poolReadingsCurrent(before, id, id)).toBe(false);
    expect(routeStillLive(route()!, id)).toBe(true);
  })).pipe(Effect.provide(TestClock.layer())));
});

it("previews only the current Hub's applied cards before the complete roster arrives", async () => {
  await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
    const { host, session, subId, deny } = yield* connect("relay");
    const poolOwner = { ...owner("1"), roster: { "a/goat": "mapped", "a/second": "second" } };
    host.push({ type: "host_status", subId, poolOwner });
    const preview = route()?.preview;
    expect(preview).toBeDefined();
    const applied = Promise.withResolvers<void>();
    const stop = preview!.subscribe(() => {
      if (preview!.getSnapshot()?.bots.length) applied.resolve();
    });
    try {
      const { client } = session;
      yield* client[orchestration.subscribeShell]({}).pipe(Stream.runDrain, Effect.forkScoped);
      yield* TestClock.adjust(1);
      const read = yield* client[channels.listBots]({ expectedPoolOwner: expectedOwner(route()!.owner) })
        .pipe(Effect.forkScoped);
      yield* TestClock.adjust(1);
      expect(read.pollUnsafe()).toBeUndefined();
      yield* Effect.promise(() => applied.promise);
      expect(preview!.getSnapshot()?.bots.map(row => row.name)).toEqual(["Hub"]);
      expect(preview!.getSnapshot()).toBe(preview!.getSnapshot());
      deny();
      expect(preview!.getSnapshot()).toBeNull();
    } finally {
      stop();
    }
  })).pipe(Effect.provide(TestClock.layer())));
});

it.each(["home", "tab", "orphan", "changed", "unavailable", "worker", "standalone"])(
  "generic thread turn checks the Hub owner for %s",
  async (scenario) => {
    await Effect.runPromise(Effect.scoped(Effect.gen(function* () {
      const { host, supervisor, session, subId, deny, refresh } = yield* connect("relay", false, false, true);
      const standalone = scenario === "standalone";
      const poolOwner = { ...owner("1"), roster: { "a/goat": "mapped", "a/member": "member" } };
      host.push({ type: "host_status", subId, ...(standalone ? {} : { poolOwner }) });
      yield* session.client[orchestration.subscribeShell]({}).pipe(Stream.runDrain, Effect.forkScoped);
      yield* TestClock.adjust(1);
      const expectedPoolOwner = expectedOwner(poolOwner);
      const threadId = ThreadId.make(["changed", "unavailable", "standalone"].includes(scenario) ? "home" : scenario);
      const captured = captureThreadPoolOwner(id);
      if (scenario === "changed") refresh("2");
      if (scenario === "unavailable") deny();
      const turn = {
        threadId, commandId: CommandId.make("turn"), creationSource: "mobile" as const,
        message: { messageId: MessageId.make("message"), role: "user" as const, text: "question", attachments: [] },
        runtimeMode: "full-access" as const, interactionMode: "default" as const,
        dispatchMode: scenario === "tab" ? "queue" as const : "start" as const,
        botChat: scenario === "worker" ? undefined : threadBotChat([entry], id, threadId, captured),
      };
      const outcome = yield* startThreadTurn(turn).pipe(
        Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, supervisor), Effect.exit,
      );
      const sent = host.sent.filter(frame => frame.type === "send_input");
      if (["changed", "unavailable", "orphan"].includes(scenario)) {
        expect(sent).toEqual([]);
        expect(outcome._tag).toBe("Failure");
        if (outcome._tag === "Failure") {
          expect(Cause.squash(outcome.cause)).toMatchObject({
            message: "The Hub or its bot list changed or is unavailable. Reopen the chat before sending.",
          });
        }
      } else {
        expect(outcome._tag).toBe("Success");
        expect(sent).toHaveLength(1);
        if (standalone || scenario === "worker") expect(sent[0]).not.toHaveProperty("expectedPoolOwner");
        else expect(sent[0]?.expectedPoolOwner).toEqual(expectedPoolOwner);
      }
    })).pipe(
      Effect.provide(TestClock.layer()),
      Effect.provideService(SecureRandom.SecureRandom, SecureRandom.make(size => new Uint8Array(size))),
    ));
  },
);
