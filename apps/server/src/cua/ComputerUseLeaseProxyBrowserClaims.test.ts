import { reservationRefusal } from "./ComputerUseLeaseMessages.ts";
import { classifyFailure } from "@goat/contracts/agentSurface/envelope";
import { deniedCallApp } from "./ComputerUseCallSafety.ts";
import { describe, expect, it } from "vite-plus/test";
import {
  manifestApplied,
  browserReplyOutsideClaim,
  scopeBrowserCall,
  refusesClaimedBrowserDesktopCall,
  supportsBrowserClaims,
} from "./ComputerUseLeaseProxyBrowserClaims.ts";
import { assert, it as effectIt } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Deferred from "effect/Deferred";
import { active, call, harness as makeHarness } from "./ComputerUseLeaseProxy.testkit.ts";

const harness = (options: Parameters<typeof makeHarness>[0] = {}) =>
  makeHarness({ autoAppListing: true, ...options });

describe("browser claim capability", () => {
  it("requires origin_scope on the driver's get_browser_state schema", () => {
    expect(supportsBrowserClaims({ tools: [] })).toBe(false);
    expect(
      supportsBrowserClaims({
        tools: [{ name: "get_browser_state", inputSchema: { properties: {} } }],
      }),
    ).toBe(false);
    expect(
      supportsBrowserClaims({
        tools: [{ name: "other", inputSchema: { properties: { origin_scope: {} } } }],
      }),
    ).toBe(false);
    expect(
      supportsBrowserClaims({
        tools: [
          {
            name: "get_browser_state",
            inputSchema: { properties: { origin_scope: { type: "array" } } },
          },
        ],
      }),
    ).toBe(true);
  });
});

it("requires the applied manifest hash and no reload error", () => {
  const hash = "a".repeat(64);
  expect(
    manifestApplied(
      { capability_manifest: { sha256: hash, file_sha256: hash, reload_error: null } },
      hash,
    ),
  ).toBe(true);
  expect(
    manifestApplied(
      { capability_manifest: { sha256: hash, file_sha256: "b".repeat(64), reload_error: null } },
      hash,
    ),
  ).toBe(false);
  expect(
    manifestApplied(
      { capability_manifest: { sha256: hash, file_sha256: hash, reload_error: "invalid" } },
      hash,
    ),
  ).toBe(false);
  expect(manifestApplied({}, hash)).toBe(false);
});

it("accepts the driver capability manifest only when applied and file hashes agree", () => {
  const hash = "a".repeat(64);
  expect(
    manifestApplied(
      { capability_manifest: { sha256: hash, file_sha256: hash, reload_error: null } },
      hash,
    ),
  ).toBe(true);
  expect(
    manifestApplied(
      { capability_manifest: { sha256: "b".repeat(64), file_sha256: hash, reload_error: null } },
      hash,
    ),
  ).toBe(false);
  expect(
    manifestApplied(
      { capability_manifest: { sha256: hash, file_sha256: hash, reload_error: "invalid" } },
      hash,
    ),
  ).toBe(false);
});

it("detects an out-of-scope claimed tab reply without treating redacted other tabs as evidence", () => {
  const claim = {
    claimId: "claim-1",
    claimGeneration: 1,
    pid: 42,
    windowId: 7,
    targetId: "target-1",
    tabId: "tab-1",
    origins: ["https://example.test"],
  };
  expect(
    browserReplyOutsideClaim(
      { structuredContent: { refusal: { code: "browser_origin_outside_scope" } } },
      claim,
    ),
  ).toBe(true);
  expect(
    browserReplyOutsideClaim(
      { structuredContent: { tab_id: "tab-1", url: "https://other.test/secret" } },
      claim,
    ),
  ).toBe(true);
  expect(
    browserReplyOutsideClaim(
      {
        structuredContent: {
          tabs: [
            { tab_id: "tab-1", url: "https://example.test/" },
            { tab_id: "tab-2", active: false },
          ],
        },
      },
      claim,
    ),
  ).toBe(false);
});

it("withholds a semantic snapshot whose page left the grant", () => {
  const claim = {
    claimId: "claim-1",
    claimGeneration: 1,
    pid: 42,
    windowId: 7,
    targetId: "target-1",
    tabId: "tab-1",
    origins: ["https://example.test"],
  };
  // The driver's semantic_v2 snapshot: the tab id at the top, its address under page.
  const snapshot = (url: string) => ({
    structuredContent: {
      status: "ok",
      mode: "snapshot",
      target_id: "target-1",
      tab_id: "tab-1",
      snapshot: { id: "p1", format: "semantic_v2" },
      page: { url, title: "Page" },
    },
  });
  expect(browserReplyOutsideClaim(snapshot("https://other.test/secret"), claim)).toBe(true);
  expect(browserReplyOutsideClaim(snapshot("https://example.test/inbox"), claim)).toBe(false);
});

it("sends the claim's own driver target and session whatever the caller names", () => {
  const claims = [
    {
      claimId: "claim-1",
      claimGeneration: 1,
      pid: 42,
      windowId: 7,
      targetId: "target-1",
      tabId: "tab-1",
      origins: ["https://example.test"],
    },
  ];
  const scoped = scopeBrowserCall(
    "browser_click",
    { tab_id: "tab-1", target_id: "target-other", session: "someone-else", ref: "r1" },
    claims,
  );
  expect("args" in scoped && scoped.args).toEqual({
    tab_id: "tab-1",
    ref: "r1",
    target_id: "target-1",
    session: "goat-claim:claim-1",
    origin_scope: ["https://example.test"],
  });
});

it("limits browser calls to the claimed tab and replaces caller supplied origin scopes", () => {
  const claims = [
    {
      claimId: "claim-1",
      claimGeneration: 1,
      pid: 42,
      windowId: 7,
      targetId: "target-1",
      tabId: "tab-1",
      origins: ["https://example.test"],
    },
  ];
  expect(scopeBrowserCall("browser_click", { tab_id: "tab-2" }, claims)).toEqual({ refused: true });
  expect(scopeBrowserCall("browser_click", { tab_id: "tab-1" }, [])).toEqual({ refused: true });
  expect(scopeBrowserCall("browser_prepare", { pid: 42, window_id: 7 }, claims)).toEqual({
    refused: true,
  });
  expect(
    scopeBrowserCall(
      "browser_click",
      { tab_id: "tab-1", origin_scope: ["https://other.test"] },
      claims,
    ),
  ).toEqual({
    args: {
      tab_id: "tab-1",
      target_id: "target-1",
      session: "goat-claim:claim-1",
      origin_scope: ["https://example.test"],
    },
    claimId: "claim-1",
    claimGeneration: 1,
  });
  expect(
    scopeBrowserCall(
      "run_steps",
      { steps: [{ tool: "browser_click", args: { tab_id: "tab-1" } }] },
      claims,
    ),
  ).toEqual({ refused: true });
});

it("scopes browser_key to the claimed tab like other bound browser input", () => {
  const claims = [
    {
      claimId: "claim-1",
      claimGeneration: 1,
      pid: 42,
      windowId: 7,
      targetId: "target-1",
      tabId: "tab-1",
      origins: ["https://example.test"],
    },
  ];
  expect(
    scopeBrowserCall(
      "browser_key",
      {
        tab_id: "tab-1",
        key: "Enter",
        target_id: "target-other",
        session: "someone-else",
        origin_scope: ["https://other.test"],
      },
      claims,
    ),
  ).toEqual({
    args: {
      tab_id: "tab-1",
      key: "Enter",
      target_id: "target-1",
      session: "goat-claim:claim-1",
      origin_scope: ["https://example.test"],
    },
    claimId: "claim-1",
    claimGeneration: 1,
  });
  expect(scopeBrowserCall("browser_key", { tab_id: "tab-2", key: "Enter" }, claims)).toEqual({
    refused: true,
  });
});

it("refuses browser calls that name a different pid or window for the claimed tab", () => {
  const claims = [
    {
      claimId: "claim-1",
      claimGeneration: 1,
      pid: 42,
      windowId: 7,
      targetId: "target-1",
      tabId: "tab-1",
      origins: ["https://example.test"],
    },
  ];
  expect(
    scopeBrowserCall("browser_click", { tab_id: "tab-1", pid: 43, window_id: 7 }, claims),
  ).toEqual({ refused: true });
  expect(
    scopeBrowserCall("browser_click", { tab_id: "tab-1", pid: 42, window_id: 8 }, claims),
  ).toEqual({ refused: true });
});

it("refuses desktop calls to a host-wide claimed browser pid", () => {
  expect(refusesClaimedBrowserDesktopCall("click", { pid: 42, window_id: 7 }, [42])).toBe(true);
  expect(refusesClaimedBrowserDesktopCall("click", { pid: 43, window_id: 7 }, [42])).toBe(false);
  expect(
    refusesClaimedBrowserDesktopCall("run_steps", { steps: [{ tool: "click", pid: 42 }] }, [42]),
  ).toBe(true);
});

effectIt.effect("the proxy refuses a desktop call for a claimed browser pid", () =>
  Effect.gen(function* () {
    const h = yield* harness();
    yield* h.push({ ...active(), claimedBrowserPids: [42] });
    yield* h.applied;
    yield* h.send(call(1, "click", { pid: 42, window_id: 7, x: 1, y: 1 }));
    const reply = yield* h.nextToProvider;
    assert.equal(reply.id, 1);
    assert.equal(yield* h.driverQueued, 0);
  }),
);

effectIt.effect("the proxy does not send an unclaimed browser call", () =>
  Effect.gen(function* () {
    const h = yield* harness();
    yield* h.push(active());
    yield* h.applied;
    yield* h.send(call(2, "browser_click", { tab_id: "unclaimed" }));
    const result = yield* Effect.raceFirst(
      h.nextToProvider.pipe(Effect.map(() => "refused")),
      h.nextToDriver.pipe(Effect.map(() => "sent")),
    );
    assert.equal(result, "refused");
  }),
);

const supportedDriver = Effect.fn(function* (h: Effect.Success<ReturnType<typeof harness>>) {
  yield* h.send(JSON.stringify({ jsonrpc: "2.0", id: 99, method: "tools/list", params: {} }));
  assert.equal((yield* h.nextToDriver).method, "tools/list");
  yield* h.reply(
    JSON.stringify({
      jsonrpc: "2.0",
      id: 99,
      result: {
        tools: [{ name: "get_browser_state", inputSchema: { properties: { origin_scope: {} } } }],
      },
    }),
  );
  assert.equal((yield* h.nextToProvider).id, 99);
});

effectIt.effect("the proxy replaces a caller origin scope for its claimed tab", () =>
  Effect.gen(function* () {
    const h = yield* harness();
    yield* h.push({
      ...active(),
      browserClaims: [
        {
          claimId: "claim-1",
          claimGeneration: 1,
          pid: 42,
          windowId: 7,
          targetId: "target-1",
          tabId: "tab-1",
          origins: ["https://example.test"],
        },
      ],
    });
    yield* h.applied;
    yield* supportedDriver(h);
    yield* h.send(
      call(3, "browser_click", { tab_id: "tab-1", origin_scope: ["https://other.test"] }),
    );
    const result = yield* Effect.raceFirst(
      h.nextToProvider.pipe(Effect.map(() => ({ kind: "refused" as const }))),
      h.nextToDriver.pipe(Effect.map((message) => ({ kind: "sent" as const, message }))),
    );
    assert.equal(result.kind, "sent");
    if (result.kind === "sent")
      assert.deepEqual(result.message.params, {
        name: "browser_click",
        arguments: {
          tab_id: "tab-1",
          target_id: "target-1",
          session: "goat-claim:claim-1",
          origin_scope: ["https://example.test"],
        },
      });
  }),
);

effectIt.effect(
  "the proxy withholds a claimed tab reply after it navigates outside its grant",
  () =>
    Effect.gen(function* () {
      const h = yield* harness();
      yield* h.push({
        ...active(),
        browserClaims: [
          {
            claimId: "claim-1",
            claimGeneration: 1,
            pid: 42,
            windowId: 7,
            targetId: "target-1",
            tabId: "tab-1",
            origins: ["https://example.test"],
          },
        ],
      });
      yield* h.applied;
      yield* supportedDriver(h);
      yield* h.send(call(3, "get_browser_state", { tab_id: "tab-1" }));
      assert.equal((yield* h.nextToDriver).id, 3);
      yield* h.reply(
        JSON.stringify({
          jsonrpc: "2.0",
          id: 3,
          result: { structuredContent: { tab_id: "tab-1", url: "https://other.test/secret" } },
        }),
      );
      const reply = yield* h.nextToProvider;
      assert.isFalse(JSON.stringify(reply).includes("other.test"));
      assert.isFalse(JSON.stringify(reply).includes("secret"));
      yield* h.send(call(4, "browser_click", { tab_id: "tab-1" }));
      assert.equal((yield* h.nextToProvider).id, 4);
      assert.equal(yield* h.driverQueued, 0);
    }),
);

effectIt.effect("a newly claimed pid fences a desktop call held before dispatch", () =>
  Effect.gen(function* () {
    const gate = yield* Deferred.make<void>();
    const h = yield* harness({ onTarget: () => true, targetGate: gate });
    yield* h.push(active());
    yield* h.applied;
    yield* h.send(call(1, "click", { pid: 42, window_id: 7, x: 1, y: 1 }));
    yield* h.reported;
    yield* h.push({ ...active(), claimedBrowserPids: [42] });
    yield* h.applied;
    yield* Deferred.succeed(gate, undefined);
    assert.equal((yield* h.nextToProvider).id, 1);
    assert.equal(yield* h.driverQueued, 0);
  }),
);

effectIt.effect("a revoked claim fences a browser call held before dispatch", () =>
  Effect.gen(function* () {
    const gate = yield* Deferred.make<void>();
    const h = yield* harness({ onTarget: () => true, targetGate: gate });
    const claim = {
      claimId: "claim-1",
      claimGeneration: 1,
      pid: 42,
      windowId: 7,
      targetId: "target-1",
      tabId: "tab-1",
      origins: ["https://example.test"],
    };
    yield* h.push({ ...active(), browserClaims: [claim] });
    yield* h.applied;
    yield* supportedDriver(h);
    yield* h.send(call(1, "browser_click", { tab_id: "tab-1", pid: 42, window_id: 7 }));
    yield* h.reported;
    yield* h.push({ ...active(), browserClaims: [] });
    yield* h.applied;
    yield* Deferred.succeed(gate, undefined);
    assert.equal((yield* h.nextToProvider).id, 1);
    assert.equal(yield* h.driverQueued, 0);
  }),
);

effectIt.effect("the proxy refuses a claimed browser call when the driver lacks origin scope", () =>
  Effect.gen(function* () {
    const h = yield* harness();
    yield* h.push({
      ...active(),
      browserClaims: [
        {
          claimId: "claim-1",
          claimGeneration: 1,
          pid: 42,
          windowId: 7,
          targetId: "target-1",
          tabId: "tab-1",
          origins: ["https://example.test"],
        },
      ],
    });
    yield* h.applied;
    yield* h.send(JSON.stringify({ jsonrpc: "2.0", id: 10, method: "tools/list", params: {} }));
    assert.equal((yield* h.nextToDriver).method, "tools/list");
    yield* h.reply(
      JSON.stringify({
        jsonrpc: "2.0",
        id: 10,
        result: { tools: [{ name: "get_browser_state", inputSchema: { properties: {} } }] },
      }),
    );
    assert.equal((yield* h.nextToProvider).id, 10);
    yield* h.send(call(11, "browser_click", { tab_id: "tab-1" }));
    const result = yield* Effect.raceFirst(
      h.nextToProvider.pipe(Effect.map(() => "refused")),
      h.nextToDriver.pipe(Effect.map(() => "sent")),
    );
    assert.equal(result, "refused");
  }),
);

effectIt.effect(
  "reports driver capability and an origin change when withholding a claim reply",
  () =>
    Effect.gen(function* () {
      const reports: Array<unknown> = [];
      const h = yield* harness({ onBrowserClaimReport: (report) => reports.push(report) });
      yield* h.push({
        ...active(),
        browserClaims: [
          {
            claimId: "claim-1",
            claimGeneration: 2,
            pid: 42,
            windowId: 7,
            targetId: "target-1",
            tabId: "tab-1",
            origins: ["https://example.test"],
          },
        ],
      });
      yield* h.applied;
      yield* supportedDriver(h);
      assert.deepEqual(reports, [{ browserClaimsSupported: true }]);
      yield* h.send(call(3, "get_browser_state", { tab_id: "tab-1" }));
      yield* h.nextToDriver;
      yield* h.reply(
        JSON.stringify({
          jsonrpc: "2.0",
          id: 3,
          result: { structuredContent: { tab_id: "tab-1", url: "https://other.test/secret" } },
        }),
      );
      yield* h.nextToProvider;
      assert.deepEqual(reports, [
        { browserClaimsSupported: true },
        { browserClaimEnded: { claimId: "claim-1", claimGeneration: 2, reason: "origin_changed" } },
      ]);
    }),
);

effectIt.effect("withholds a reply from a blocked origin even when it was granted", () =>
  Effect.gen(function* () {
    const reports: Array<unknown> = [];
    const h = yield* harness({ onBrowserClaimReport: (report) => reports.push(report) });
    yield* h.push({
      ...active(),
      browserClaims: [
        {
          claimId: "claim-1",
          claimGeneration: 2,
          pid: 42,
          windowId: 7,
          targetId: "target-1",
          tabId: "tab-1",
          origins: ["https://example.test", "https://blocked.test"],
          blockedHosts: ["blocked.test"],
        },
      ],
    });
    yield* h.applied;
    yield* supportedDriver(h);
    yield* h.send(call(3, "get_browser_state", { tab_id: "tab-1" }));
    yield* h.nextToDriver;
    yield* h.reply(
      JSON.stringify({
        jsonrpc: "2.0",
        id: 3,
        result: {
          structuredContent: {
            tab_id: "tab-1",
            url: "https://blocked.test/secret",
            private: "must not reach agent",
          },
        },
      }),
    );
    const answer = yield* h.nextToProvider;
    assert.notInclude(JSON.stringify(answer), "must not reach agent");
    assert.deepEqual(reports.at(-1), {
      browserClaimEnded: { claimId: "claim-1", claimGeneration: 2, reason: "blocked_url" },
    });
  }),
);

effectIt.effect("withholds a claimed reply that has no URL when that claim origin is blocked", () =>
  Effect.gen(function* () {
    const secret = { tab_id: "tab-1", title: "secret title" };
    const claim = {
      claimId: "claim-1",
      claimGeneration: 2,
      pid: 42,
      windowId: 7,
      targetId: "target-1",
      tabId: "tab-1",
      origins: ["https://blocked.test"],
    };
    const local = yield* harness();
    yield* local.push({
      ...active(),
      browserClaims: [{ ...claim, blockedHosts: ["blocked.test"] }],
    });
    yield* local.applied;
    yield* supportedDriver(local);
    yield* local.send(call(3, "get_browser_state", { tab_id: "tab-1" }));
    yield* local.nextToDriver;
    yield* local.reply(
      JSON.stringify({ jsonrpc: "2.0", id: 3, result: { structuredContent: secret } }),
    );
    assert.notInclude(JSON.stringify(yield* local.nextToProvider), "secret title");
    const remote = yield* harness({
      judgeBrowserClaimReply: () => Effect.succeed(false),
    });
    yield* remote.push({ ...active(), browserClaims: [claim] });
    yield* remote.applied;
    yield* supportedDriver(remote);
    yield* remote.send(call(4, "get_browser_state", { tab_id: "tab-1" }));
    yield* remote.nextToDriver;
    yield* remote.reply(
      JSON.stringify({ jsonrpc: "2.0", id: 4, result: { structuredContent: secret } }),
    );
    assert.notInclude(JSON.stringify(yield* remote.nextToProvider), "secret title");
  }),
);

effectIt.effect("withholds a claimed read when the reply report fails", () =>
  Effect.gen(function* () {
    const h = yield* harness({
      judgeBrowserClaimReply: () => Effect.die("report failed"),
    });
    yield* h.push({
      ...active(),
      browserClaims: [
        {
          claimId: "claim-1",
          claimGeneration: 2,
          pid: 42,
          windowId: 7,
          targetId: "target-1",
          tabId: "tab-1",
          origins: ["https://example.test"],
        },
      ],
    });
    yield* h.applied;
    yield* supportedDriver(h);
    yield* h.send(call(5, "get_browser_state", { tab_id: "tab-1" }));
    yield* h.nextToDriver;
    yield* h.reply(
      JSON.stringify({
        jsonrpc: "2.0",
        id: 5,
        result: { structuredContent: { tab_id: "tab-1", title: "secret title" } },
      }),
    );
    const answer = yield* h.nextToProvider;
    assert.notInclude(JSON.stringify(answer), "secret title");
    const released = h.reservations.find((item) => item.action === "release");
    assert.equal(
      released !== undefined && "notSent" in released && released.notSent === true,
      true,
    );
  }),
);

effectIt.effect("withholds a claimed write reply without saying the call was not sent", () =>
  Effect.gen(function* () {
    const h = yield* harness({
      judgeBrowserClaimReply: () => Effect.succeed(false),
    });
    yield* h.push({
      ...active(),
      browserClaims: [
        {
          claimId: "claim-1",
          claimGeneration: 2,
          pid: 42,
          windowId: 7,
          targetId: "target-1",
          tabId: "tab-1",
          origins: ["https://example.test"],
        },
      ],
    });
    yield* h.applied;
    yield* supportedDriver(h);
    yield* h.send(call(6, "browser_click", { tab_id: "tab-1" }));
    yield* h.nextToDriver;
    yield* h.reply(
      JSON.stringify({
        jsonrpc: "2.0",
        id: 6,
        result: { structuredContent: { tab_id: "tab-1", title: "secret title" } },
      }),
    );
    const answer = yield* h.nextToProvider;
    assert.notInclude(JSON.stringify(answer), "secret title");
    const released = h.reservations.find((item) => item.action === "release");
    assert.equal(
      released !== undefined && "notSent" in released && released.notSent === true,
      false,
    );
  }),
);

effectIt.effect("a claim admits only its own tab under app-restricted control", () =>
  Effect.gen(function* () {
    const h = yield* harness();
    const claim = {
      claimId: "claim-1",
      claimGeneration: 1,
      pid: 42,
      windowId: 7,
      targetId: "target-1",
      tabId: "tab-1",
      origins: ["https://example.test"],
    };
    yield* h.push({
      ...active(undefined, ["other.app"]),
      browserClaims: [claim],
      claimedBrowserPids: [42],
    });
    yield* h.applied;
    yield* supportedDriver(h);
    yield* h.send(call(1, "browser_click", { tab_id: "tab-1" }));
    const result = yield* Effect.raceFirst(
      h.nextToProvider.pipe(Effect.map(() => "refused")),
      h.nextToDriver.pipe(Effect.map(() => "sent")),
    );
    assert.equal(result, "sent");
    yield* h.send(call(2, "browser_click", { tab_id: "tab-2", pid: 42, window_id: 7 }));
    assert.equal((yield* h.nextToProvider).id, 2);
    yield* h.send(call(3, "click", { pid: 42, window_id: 7, x: 1, y: 1 }));
    assert.equal((yield* h.nextToProvider).id, 3);
    yield* h.push({ ...active(undefined, ["other.app"]), browserClaims: [] });
    yield* h.applied;
    yield* h.send(call(4, "browser_click", { tab_id: "tab-1", pid: 42, window_id: 7 }));
    assert.equal((yield* h.nextToProvider).id, 4);
  }),
);

effectIt.effect("an app-restricted claim generation change fences a held page call", () =>
  Effect.gen(function* () {
    const gate = yield* Deferred.make<void>();
    const h = yield* harness({ onTarget: () => true, targetGate: gate });
    const claim = {
      claimId: "claim-1",
      claimGeneration: 1,
      pid: 42,
      windowId: 7,
      targetId: "target-1",
      tabId: "tab-1",
      origins: ["https://example.test"],
    };
    yield* h.push({ ...active(undefined, ["other.app"]), browserClaims: [claim] });
    yield* h.applied;
    yield* supportedDriver(h);
    yield* h.send(call(1, "browser_click", { tab_id: "tab-1", pid: 42, window_id: 7 }));
    yield* h.reported;
    yield* h.push({
      ...active(undefined, ["other.app"]),
      browserClaims: [{ ...claim, claimGeneration: 2 }],
    });
    yield* h.applied;
    yield* Deferred.succeed(gate, undefined);
    assert.equal((yield* h.nextToProvider).id, 1);
    assert.equal(yield* h.driverQueued, 0);
  }),
);

effectIt.effect("a browser claim cannot override the organization app denylist", () =>
  Effect.gen(function* () {
    const h = yield* harness({
      reservation: (request) =>
        Effect.sync(() => {
          if (request.action !== "reserve") return { status: "released" } as const;
          const app = deniedCallApp(request, ["com.apple.calculator"]);
          return app === undefined
            ? ({ status: "admitted", reservationId: null } as const)
            : ({ status: "refused", detail: "app_not_allowed", app } as const);
        }),
    });
    yield* h.push({
      ...active(),
      browserClaims: [
        {
          claimId: "claim-1",
          claimGeneration: 1,
          pid: 42,
          windowId: 7,
          targetId: "target-1",
          tabId: "tab-1",
          origins: ["https://example.test"],
        },
      ],
    });
    yield* h.applied;
    yield* supportedDriver(h);
    yield* h.send(call(3, "browser_click", { tab_id: "tab-1" }));
    assert.include(JSON.stringify(yield* h.nextToProvider), "app_not_allowed");
    assert.equal(yield* h.driverQueued, 0);
  }),
);

it("explains a blocked site and classifies it as permission denied", () => {
  expect(reservationRefusal("blocked_url", undefined)).toBe(
    "This site is blocked in GOAT's browser settings.",
  );
  expect(classifyFailure("blocked_url", "blocked_url")).toMatchObject({
    code: "permission_denied",
  });
});

effectIt.effect(
  "lets the server judge a claimed reply when this process's block list is stale",
  () =>
    Effect.gen(function* () {
      const reports: Array<unknown> = [];
      const h = yield* harness({
        judgeBrowserClaimReply: (report) =>
          Effect.sync(() => {
            reports.push(report);
            return true;
          }),
      });
      yield* h.push({
        ...active(),
        browserClaims: [
          {
            claimId: "claim-1",
            claimGeneration: 2,
            pid: 42,
            windowId: 7,
            targetId: "target-1",
            tabId: "tab-1",
            origins: ["https://unblocked.test"],
            blockedHosts: ["unblocked.test"],
          },
        ],
      });
      yield* h.applied;
      yield* supportedDriver(h);
      yield* h.send(call(6, "get_browser_state", { tab_id: "tab-1" }));
      yield* h.nextToDriver;
      yield* h.reply(
        JSON.stringify({
          jsonrpc: "2.0",
          id: 6,
          result: { structuredContent: { tab_id: "tab-1", title: "page title" } },
        }),
      );
      assert.include(JSON.stringify(yield* h.nextToProvider), "page title");
      assert.deepEqual(reports, [
        { type: "browserClaimReply", claimId: "claim-1", claimGeneration: 2, urls: [] },
      ]);
    }),
);

describe("claimed browser URL scheme and origin enforcement", () => {
  const claims = [
    {
      claimId: "claim-1",
      claimGeneration: 1,
      pid: 42,
      windowId: 7,
      targetId: "target-1",
      tabId: "tab-1",
      origins: ["https://example.test"],
      blockedHosts: ["blocked.test"],
    },
  ];

  it("refuses non-web URL schemes including mixed-case variants before dispatch", () => {
    for (const url of [
      "javascript:alert(1)",
      "JavaScript:alert(1)",
      "data:text/html,<script>alert(1)</script>",
      "DATA:text/plain,hello",
      "file:///etc/passwd",
      "FILE:///etc/hosts",
      "chrome://settings",
      "ChRoMe://extensions",
      "blob:https://example.test/1234",
      "BLOB:https://example.test/5678",
      "about:blank",
    ]) {
      const result = scopeBrowserCall("browser_navigate", { tab_id: "tab-1", url }, claims);
      expect(result, url).toMatchObject({ refused: true, reason: "disallowed_scheme" });
    }
    expect(scopeBrowserCall("browser_navigate", { tab_id: "tab-1", url: "   " }, claims)).toEqual({
      refused: true,
      reason: "invalid_url",
    });
  });

  it("resolves relative URLs against the claimed tab origin before checking scheme, blocked hosts, and origin scope", () => {
    const allowed = scopeBrowserCall(
      "browser_navigate",
      { tab_id: "tab-1", url: "/settings?tab=security" },
      claims,
    );
    expect("args" in allowed).toBe(true);
    expect(
      scopeBrowserCall(
        "browser_navigate",
        { tab_id: "tab-1", url: "//blocked.test/secret" },
        claims,
      ),
    ).toEqual({
      refused: true,
      reason: "blocked_url",
    });
    expect(
      scopeBrowserCall("browser_navigate", { tab_id: "tab-1", url: "//other.test/page" }, claims),
    ).toEqual({
      refused: true,
      reason: "origin_outside_scope",
    });
    expect(
      browserReplyOutsideClaim(
        { structuredContent: { tab_id: "tab-1", url: "blob:https://example.test/abc" } },
        claims[0]!,
      ),
    ).toBe(true);
  });

  effectIt.effect(
    "the proxy refuses disallowed URL schemes on claimed browser calls without sending to the driver",
    () =>
      Effect.gen(function* () {
        const h = yield* harness();
        yield* h.push({
          ...active(),
          browserClaims: [
            {
              claimId: "claim-1",
              claimGeneration: 1,
              pid: 42,
              windowId: 7,
              targetId: "target-1",
              tabId: "tab-1",
              origins: ["https://example.test"],
            },
          ],
        });
        yield* h.applied;
        yield* supportedDriver(h);
        for (const [index, url] of [
          "javascript:alert(1)",
          "JavaScript:void(0)",
          "data:text/html,hi",
          "file:///etc/passwd",
          "chrome://settings",
          "blob:https://example.test/id",
        ].entries()) {
          yield* h.send(call(100 + index, "browser_navigate", { tab_id: "tab-1", url }));
          const reply = yield* h.nextToProvider;
          assert.equal(reply.id, 100 + index);
          assert.equal(yield* h.driverQueued, 0);
          const structured = (
            reply.result as { structuredContent?: { safety?: { possibleCommit?: boolean } } }
          )?.structuredContent;
          assert.equal(structured?.safety?.possibleCommit, false);
          assert.include(JSON.stringify(reply), "disallowed scheme");
        }
        yield* h.send(call(200, "browser_navigate", { tab_id: "tab-1", url: "/inbox" }));
        const forwarded = yield* h.nextToDriver;
        assert.equal(forwarded.id, 200);
      }),
  );
});
