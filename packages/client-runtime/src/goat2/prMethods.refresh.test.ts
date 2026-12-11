import { describe, expect, it } from "@effect/vitest";
import { ProjectId } from "@goat2/contracts";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import { TestClock } from "effect/testing";
import type { ClientFrame } from "./frames.ts";
import {
  getGoat2PullRequestChecks,
  getGoat2PullRequestSummary,
  registerGoat2PrMethods,
  subscribeGoat2PullRequestRefreshes,
} from "./prMethods.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { recordGoat2ProjectRoot } from "./threadRegistry.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);

const SUMMARY = {
  host: "github.com",
  repository: "acme/app",
  number: 42,
  url: "https://github.com/acme/app/pull/42",
  state: "open",
  title: "Add feature",
  headBranch: "feat/x",
  baseBranch: "main",
  isDraft: false,
  updatedAt: "2026-12-03T12:00:00Z",
  syncedAt: "2026-12-03T12:00:00Z",
} as const;

const DETAIL_VALUE = {
  pullRequestDetail: {
    summary: SUMMARY,
    checks: [{ name: "ci", status: "pending", description: null, url: null }],
  },
};

const REF = { projectId: ProjectId.make("p"), repository: "acme/app", number: 42 };

type GetFrame = Extract<ClientFrame, { type: "pull_request_get" }>;
type Pending = { readonly frame: GetFrame };

/** A host whose refreshing pull_request_get answers wait until the test releases them. */
function makePrHost(options: { readonly holdRefreshes?: boolean } = {}) {
  const gets: Array<GetFrame> = [];
  const held: Array<Pending> = [];
  let subId: string | undefined;
  const host = makeHostDouble({
    command: (frame) => {
      if (frame.type !== "pull_request_get") return undefined;
      gets.push(frame);
      if (options.holdRefreshes === true && frame.refresh === true) {
        held.push({ frame });
        return undefined;
      }
      return { type: "command_result", ok: true, value: DETAIL_VALUE };
    },
    onSend: (frame) => {
      if (frame.type === "subscribe_pull_request_refreshes") subId = frame.subId;
    },
  });
  return {
    host,
    gets,
    held,
    get subId() {
      return subId;
    },
    release() {
      for (const { frame } of held.splice(0)) {
        host.push({ type: "command_result", ok: true, value: DETAIL_VALUE, reqId: frame.reqId });
      }
    },
  };
}

const PR_STATUS = { type: "host_status", subId: "status", pullRequestMethods: ["pull_request_get"], threadPrTracking: true };

describe("GOAT 2 pull request check statuses", () => {
  it("reads a check status it does not know as neutral on the phone like the web", async () => {
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "pull_request_get"
          ? {
              type: "command_result",
              ok: true,
              value: {
                pullRequestDetail: {
                  summary: SUMMARY,
                  checks: [
                    { name: "ci", status: "stale", description: null, url: null },
                    { name: "lint", status: "success", description: null, url: null },
                  ],
                },
              },
            }
          : undefined,
    });
    const checks = await run(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      host.push(PR_STATUS);
      recordGoat2ProjectRoot(wire, "p", "/work/app");
      return yield* getGoat2PullRequestChecks(wire, REF);
    })));
    expect(checks.checks.map((check) => [check.name, check.status])).toEqual([
      ["ci", "neutral"],
      ["lint", "success"],
    ]);
  });
});

describe("GOAT 2 pull request checks read freshness", () => {
  it("asks the host for fresh checks instead of its cached answer", async () => {
    const pr = makePrHost();
    const checks = await run(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(pr.host.socket);
      yield* wire.hello;
      pr.host.push(PR_STATUS);
      recordGoat2ProjectRoot(wire, "p", "/work/app");
      return yield* getGoat2PullRequestChecks(wire, REF);
    })));
    expect(checks.checks.map((check) => check.name)).toEqual(["ci"]);
    expect(pr.gets).toHaveLength(1);
    expect(pr.gets[0]).toMatchObject({ includeDetail: true, refresh: true });
  });

  it("sends one refresh for concurrent checks reads of the same pull request", async () => {
    const pr = makePrHost({ holdRefreshes: true });
    const results = await run(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(pr.host.socket);
      yield* wire.hello;
      pr.host.push(PR_STATUS);
      recordGoat2ProjectRoot(wire, "p", "/work/app");
      const first = yield* Effect.forkChild(getGoat2PullRequestChecks(wire, REF));
      const second = yield* Effect.forkChild(getGoat2PullRequestChecks(wire, REF));
      // Let both reads reach the wire (or wait behind the first) before the host answers.
      for (let i = 0; i < 20; i++) yield* Effect.yieldNow;
      pr.release();
      return yield* Effect.all([Fiber.join(first), Fiber.join(second)]);
    })));
    expect(results.map((result) => result.checks.length)).toEqual([1, 1]);
    expect(pr.gets.filter((frame) => frame.refresh === true)).toHaveLength(1);
  });

  it.effect("refreshes checks again once the last refresh is older than the checks cache window", () =>
    Effect.scoped(Effect.gen(function* () {
      const pr = makePrHost();
      const wire = yield* makeGoat2Wire(pr.host.socket);
      yield* wire.hello;
      pr.host.push(PR_STATUS);
      recordGoat2ProjectRoot(wire, "p", "/work/app");
      yield* getGoat2PullRequestChecks(wire, REF);
      yield* getGoat2PullRequestChecks(wire, REF);
      yield* TestClock.adjust("16 seconds");
      yield* getGoat2PullRequestChecks(wire, REF);
      expect(pr.gets.map((frame) => frame.refresh === true)).toEqual([true, false, true]);
    })),
  );
});

describe("GOAT 2 pull request refresh stream", () => {
  it("subscribes to the host's refresh epochs and emits each new one", async () => {
    const pr = makePrHost();
    const outcome = await run(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(pr.host.socket);
      yield* wire.hello;
      pr.host.push(PR_STATUS);
      recordGoat2ProjectRoot(wire, "p", "/work/app");
      const seen: Array<number> = [];
      const fiber = yield* Effect.forkChild(
        Stream.runForEach(subscribeGoat2PullRequestRefreshes(wire), (epoch) =>
          Effect.sync(() => { seen.push(epoch); })),
      );
      const settle = Effect.gen(function* () { for (let i = 0; i < 20; i++) yield* Effect.yieldNow; });
      yield* settle;
      expect(pr.subId).toBeTypeOf("string");
      pr.host.push({ type: "pull_request_refreshes", subId: pr.subId, epoch: 3 });
      yield* settle;
      // The first epoch only reports where the host is; it does not make reads owe a refresh.
      yield* getGoat2PullRequestSummary(wire, REF);
      pr.host.push({ type: "pull_request_refreshes", subId: pr.subId, epoch: 3 });
      pr.host.push({ type: "pull_request_refreshes", subId: pr.subId, epoch: 4 });
      yield* settle;
      // A pushed refresh makes the next read of any pull request ask the host for fresh data.
      yield* getGoat2PullRequestSummary(wire, REF);
      pr.host.push({ type: "pull_request_refreshes", subId: pr.subId, epoch: 5 });
      yield* settle;
      yield* Fiber.interrupt(fiber);
      return seen;
    })));
    expect(outcome).toEqual([3, 4, 5]);
    expect(pr.host.sent.filter((frame) => frame.type === "subscribe_pull_request_refreshes")).toHaveLength(1);
    expect(pr.gets.map((frame) => frame.refresh === true)).toEqual([false, true]);
  });

  it("serves the method through the session registration", async () => {
    const pr = makePrHost();
    const first = await run(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(pr.host.socket);
      yield* wire.hello;
      pr.host.push(PR_STATUS);
      const methods = registerGoat2PrMethods();
      const stream = methods["pullRequests.subscribeRefreshes"](wire) as Stream.Stream<number>;
      const fiber = yield* Effect.forkChild(Stream.runHead(stream));
      for (let i = 0; i < 20; i++) yield* Effect.yieldNow;
      pr.host.push({ type: "pull_request_refreshes", subId: pr.subId, epoch: 7 });
      return yield* Fiber.join(fiber);
    })));
    expect(first._tag === "Some" ? first.value : undefined).toBe(7);
  });

  it("keeps the single emission for a host without pull request tracking", async () => {
    const pr = makePrHost();
    const seen = await run(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(pr.host.socket);
      yield* wire.hello;
      pr.host.push({ type: "host_status", subId: "status", pullRequestMethods: ["pull_request_get"] });
      const fiber = yield* Effect.forkChild(Stream.runCollect(subscribeGoat2PullRequestRefreshes(wire)));
      for (let i = 0; i < 20; i++) yield* Effect.yieldNow;
      pr.host.drop();
      return yield* Fiber.join(fiber);
    })));
    expect(Array.from(seen)).toEqual([0]);
    expect(pr.host.sent.some((frame) => frame.type === "subscribe_pull_request_refreshes")).toBe(false);
  });

  it("falls back to the single emission when the host refuses the refresh feed", async () => {
    const host = makeHostDouble({
      onSend: (frame, { push }) => {
        if (frame.type === "subscribe_pull_request_refreshes") {
          push({ type: "error", subId: frame.subId, code: "not_available", message: "forge is not available on this host" });
        }
      },
    });
    const seen = await run(Effect.scoped(Effect.gen(function* () {
      const wire = yield* makeGoat2Wire(host.socket);
      yield* wire.hello;
      host.push(PR_STATUS);
      const fiber = yield* Effect.forkChild(Stream.runCollect(subscribeGoat2PullRequestRefreshes(wire)));
      for (let i = 0; i < 20; i++) yield* Effect.yieldNow;
      host.drop();
      return yield* Fiber.join(fiber);
    })));
    expect(Array.from(seen)).toEqual([0]);
  });
});

