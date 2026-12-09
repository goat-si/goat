// Browser 4.1 secret-fill P0 invariants for @goat2/browser-helper (tabSecretFill.ts, tabGuards.ts, deliverySession.ts):
// (a) the thread's delivery fence keeps a filled value from leaving split across replies or fields;
// (b) fills and evaluates share a per-(thread, origin) gate, the live origin is re-checked after every await, and the
//     post-fill fence follows the navigation history entry;
// (c) secret values reach the page only as typed Runtime.callFunctionOn arguments, never in script text;
// (d) every refusal given before the page is touched is one the host treats as nothing typed.
import assert from "node:assert/strict";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { describe, it } from "vitest";
import { discoverBrowserExecutable } from "../src/browserDiscovery.ts";
import { DeliverySessions } from "../src/deliverySession.ts";
import { TabGuardStore } from "../src/tabGuards.ts";
import { TabManager } from "../src/tabManager.ts";
import { executeTabSecretFill } from "../src/tabSecretFill.ts";
import type { ScreenTabOutcome } from "../src/observation.ts";
import { createManager, FakePage } from "./fakeBrowserFixture.ts";

function tabRefOf(result: { readonly outcome: ScreenTabOutcome }) {
  assert.equal(result.outcome.kind, "ok");
  assert.ok(result.outcome.tabRef);
  return result.outcome.tabRef;
}

// The host spends a one-use secret ref unless the refusal is one of these (REFUSED_BEFORE_TYPING in
// crates/goat2-host-screen/src/screen/tabs/secret_fill.rs): the helper may give only these before it touches the page.
const HOST_REFUSED_BEFORE_TYPING: ReadonlySet<string> = new Set([
  "not_sent",
  "browser_unavailable",
  "browser_not_installed",
  "helper_unavailable",
  "user_in_control",
  "not_in_control",
  "not_owner",
  "lease_lost",
  "stale_generation",
  "origin_mismatch",
  "expired",
  "redaction_refused",
  "redaction_history_lost",
  "params_not_allowed",
  "method_not_allowed",
  "request_id_required",
  "unsupported_op",
  "version_unsupported",
  "not_authorized",
]);

// Synthetic values, assembled so no literal credential sits in the source.
const SECRET = ["Zebra", "Kite", "7731"].join("-");
const INJECTION_SHAPED = ['p"w', "'); window.leak = 1; ('", "</script>", "$" + "{globalThis}", "\\x", "\u2028end"].join("|");

function ctxFor(page: FakePage, guards: TabGuardStore, requestId: string, extra?: { remainingMs?: () => number }) {
  return {
    tabId: "tab-a",
    threadKey: "env:p0",
    page,
    guards,
    requestId,
    remainingMs: extra?.remainingMs ?? (() => 5000),
  };
}

async function freshPage(url: string): Promise<{ page: FakePage; guards: TabGuardStore }> {
  const page = new FakePage();
  await page.goto(url);
  armEvaluateFill(page);
  const guards = new TabGuardStore();
  guards.registerTab("tab-a", "env:p0");
  return { page, guards };
}

/**
 * Lets an evaluate-based fill (script text through evaluateExpression, the transport these invariants replace) also
 * succeed on the fake page, so each test fails on its security assertion when run against that transport.
 */
function armEvaluateFill(page: FakePage): void {
  page.evaluateHook = async () => ({ ok: true, value: { status: "ok", delivery: "complete" } });
}

describe("Browser 4.1 secret fill P0 invariants", () => {
  it("(c) secret values reach the page only as typed call arguments, never in script text", async () => {
    const cases: ReadonlyArray<{ readonly op: "fill_secret" | "fill_login" | "fill_card"; readonly request: Record<string, unknown>; readonly secrets: ReadonlyArray<string> }> = [
      { op: "fill_secret", request: { value: INJECTION_SHAPED }, secrets: [INJECTION_SHAPED] },
      { op: "fill_secret", request: { value: INJECTION_SHAPED, target: { kind: "selector", selector: "#pw" } }, secrets: [INJECTION_SHAPED] },
      { op: "fill_secret", request: { value: INJECTION_SHAPED, target: { kind: "ref", elementRef: { backendNodeId: 7 } } }, secrets: [INJECTION_SHAPED] },
      { op: "fill_secret", request: { value: "482913", kind: "one_time_code" }, secrets: ["482913"] },
      {
        op: "fill_login",
        request: { credentials: { username: "user-" + SECRET, password: INJECTION_SHAPED }, target: { kind: "selector", selector: "form #user" } },
        secrets: ["user-" + SECRET, INJECTION_SHAPED],
      },
      { op: "fill_card", request: { card: { number: "4111111111111111", cvc: "987" } }, secrets: ["4111111111111111"] },
    ];
    for (const [index, { op, request, secrets }] of cases.entries()) {
      const { page, guards } = await freshPage("https://vault.example/login");
      const outcome = await executeTabSecretFill(ctxFor(page, guards, "req-c-" + index), op, { origin: "https://vault.example", ...request });
      assert.equal(outcome.kind, "ok", op + " #" + index);
      assert.deepEqual(page.actions.filter((a) => a.startsWith("eval:")), [], op + " #" + index + ": no evaluateExpression for a fill");
      assert.equal(page.fillCalls.length, 1, op + " #" + index);
      for (const call of page.cdpCalls) {
        const { arguments: _args, ...rest } = (call.params ?? {}) as Record<string, unknown>;
        const scriptText = JSON.stringify(rest);
        for (const secret of secrets) {
          assert.equal(scriptText.includes(secret), false, op + " #" + index + ": " + call.method + " script text must not hold a secret");
        }
      }
      const delivered = JSON.stringify(page.fillCalls[0]?.args ?? []);
      for (const secret of secrets) assert.ok(delivered.includes(JSON.stringify(secret).slice(1, -1)), op + " #" + index + ": secret travels as an argument");
      assert.equal(page.fillCalls[0]?.args[0], "https://vault.example", "expected origin travels as an argument");
    }
  });

  it("(a) a filled value split across replies or fields never leaves the helper", async () => {
    const { manager, harness } = createManager();
    try {
      const openA = await manager.handleTabRequest({ id: "a-open-a", threadKey: "env:p0a", request: { op: "open", url: "https://vault.example/login" } });
      const refA = tabRefOf(openA);
      armEvaluateFill(harness.pages[0]!);
      const fill = await manager.handleTabRequest({ id: "a-fill", threadKey: "env:p0a", request: { op: "fill_secret", tabRef: refA, origin: "https://vault.example", value: SECRET } });
      assert.equal(fill.outcome.kind, "ok");

      const openB = await manager.handleTabRequest({ id: "a-open-b", threadKey: "env:p0a", request: { op: "open", url: "https://other.example/" } });
      const refB = tabRefOf(openB);
      const pageB = harness.pages[1]!;
      const evaluateB = async (id: string, value: unknown) => {
        pageB.evaluateHook = async () => ({ ok: true, value });
        return (await manager.handleTabRequest({ id, threadKey: "env:p0a", request: { op: "evaluate", tabRef: refB, expression: "page()" } })).outcome;
      };
      assert.deepEqual(await evaluateB("a-eval-plain", "hello world"), { kind: "ok", value: { result: "hello world" }, receipt: { kind: "dispatched", requestId: "a-eval-plain" } });
      // Two halves in two replies: the second would complete the value.
      assert.equal((await evaluateB("a-eval-half-1", "zebra-kite")).kind, "ok");
      assert.deepEqual(await evaluateB("a-eval-half-2", "kite-7731"), { kind: "unknown", reason: "lost_channel" });
      // Two halves in two fields of one reply.
      assert.deepEqual(await evaluateB("a-eval-fields", ["Zebra-Ki", "te-7731"]), { kind: "unknown", reason: "lost_channel" });
      // Split at a reply boundary (contiguous with what was already sent).
      assert.equal((await evaluateB("a-eval-tail-1", "note: Zebra-Ki")).kind, "ok");
      assert.deepEqual(await evaluateB("a-eval-tail-2", "te-7731 end"), { kind: "unknown", reason: "lost_channel" });

      // A read reply that would carry the value is refused (the per-call masking does not cover a tab title).
      const openC = await manager.handleTabRequest({ id: "a-open-c", threadKey: "env:p0a", request: { op: "open", url: "https://third.example/" } });
      harness.pages[2]!.currentTitle = "Welcome " + SECRET;
      assert.deepEqual(
        (await manager.handleTabRequest({ id: "a-status-c", threadKey: "env:p0a", request: { op: "status", tabRef: tabRefOf(openC) } })).outcome,
        { kind: "refused", reason: "redaction_refused" },
      );
      // Another thread never filled the value: its replies are untouched.
      const openD = await manager.handleTabRequest({ id: "a-open-d", threadKey: "env:p0a-other", request: { op: "open", url: "https://third.example/" } });
      harness.pages[3]!.currentTitle = "Welcome " + SECRET;
      assert.equal((await manager.handleTabRequest({ id: "a-status-d", threadKey: "env:p0a-other", request: { op: "status", tabRef: tabRefOf(openD) } })).outcome.kind, "ok");
    } finally {
      await manager.shutdown();
    }
  });

  it("(a) the delivery fence matches a short value only as a whole word, a long one anywhere", () => {
    const fence = new DeliverySessions();
    assert.equal(fence.remember("t", ["987", "4111222233334444"]), true);
    // A CVC inside a port number or across adjacent fields that run on into a word is not the CVC.
    assert.deepEqual(fence.admit("t", ["http://127.0.0.1:38987/cards", "1000001", "98", "7x"]), { kind: "admitted" });
    assert.deepEqual(fence.admit("t", ["cvc: 987."]), { kind: "refused", reason: "redaction_refused" });
    // A card number inside a longer run of digits is still the card number.
    assert.deepEqual(fence.admit("t", ["id 9041112222333344445"]), { kind: "refused", reason: "redaction_refused" });
    // Another thread never filled these values.
    assert.deepEqual(fence.admit("u", ["cvc: 987."]), { kind: "admitted" });
  });

  it("(b) going back to the filled history entry engages the fence again", async () => {
    const { manager, harness } = createManager();
    try {
      const opened = await manager.handleTabRequest({ id: "b-open", threadKey: "env:p0b", request: { op: "open", url: "https://vault.example/login" } });
      const ref = tabRefOf(opened);
      armEvaluateFill(harness.pages[0]!);
      assert.equal((await manager.handleTabRequest({ id: "b-fill", threadKey: "env:p0b", request: { op: "fill_secret", tabRef: ref, origin: "https://vault.example", value: SECRET } })).outcome.kind, "ok");
      assert.equal((await manager.handleTabRequest({ id: "b-nav", threadKey: "env:p0b", request: { op: "navigate", tabRef: ref, url: "https://vault.example/next" } })).outcome.kind, "ok");
      assert.equal(
        (await manager.handleTabRequest({ id: "b-eval-next", threadKey: "env:p0b", request: { op: "evaluate", tabRef: ref, expression: "1" } })).outcome.kind,
        "ok",
        "a new history entry is not fenced",
      );
      assert.equal((await manager.handleTabRequest({ id: "b-back", threadKey: "env:p0b", request: { op: "history", tabRef: ref, direction: "back" } })).outcome.kind, "ok");
      for (const [id, op] of [["b-eval-back", "evaluate"], ["b-shot-back", "screenshot"], ["b-fetch-back", "fetch"]] as const) {
        const request = op === "evaluate" ? { op, tabRef: ref, expression: "1" } : op === "fetch" ? { op, tabRef: ref, url: "https://vault.example/next" } : { op, tabRef: ref };
        assert.deepEqual(
          (await manager.handleTabRequest({ id, threadKey: "env:p0b", request })).outcome,
          { kind: "refused", reason: "redaction_refused" },
          op + " must be fenced on the filled history entry, whatever its new loaderId",
        );
      }
    } finally {
      await manager.shutdown();
    }
  });

  it("(b) the live origin is checked again after every await, before the page is touched", async () => {
    for (const trigger of ["Page.getNavigationHistory", "Runtime.evaluate", "DOM.resolveNode"]) {
      const { page, guards } = await freshPage("https://vault.example/login");
      const base = page.sendCdp.bind(page);
      page.sendCdp = async (method, params) => {
        const reply = await base(method, params);
        // A navigation to another origin commits while the helper waits on this call.
        if (method === trigger) page.currentUrl = "https://evil.example/landing";
        return reply;
      };
      const target = trigger === "DOM.resolveNode" ? { target: { kind: "ref", elementRef: { backendNodeId: 9 } } } : {};
      const outcome = await executeTabSecretFill(ctxFor(page, guards, "req-o-" + trigger), "fill_secret", { origin: "https://vault.example", value: SECRET, ...target });
      assert.deepEqual(outcome, { kind: "refused", reason: "origin_mismatch" }, trigger);
      assert.equal(page.fillCalls.length, 0, trigger + ": the page must not be touched");
      assert.deepEqual(page.actions.filter((a) => a.startsWith("eval:")), [], trigger);
    }
  });

  it("(b) a same-origin evaluate on another tab waits for an in-flight fill and is then refused", async () => {
    const { manager, harness } = createManager();
    try {
      const openA = await manager.handleTabRequest({ id: "g-open-a", threadKey: "env:p0g", request: { op: "open", url: "https://app.example/login" } });
      const openB = await manager.handleTabRequest({ id: "g-open-b", threadKey: "env:p0g", request: { op: "open", url: "https://app.example/home" } });
      const pageA = harness.pages[0]!;
      armEvaluateFill(pageA);
      const pageB = harness.pages[1]!;
      let release: () => void = () => undefined;
      const held = new Promise<void>((resolve) => {
        release = resolve;
      });
      let anchorReached: () => void = () => undefined;
      const reachedAnchor = new Promise<void>((resolve) => {
        anchorReached = resolve;
      });
      const base = pageA.sendCdp.bind(pageA);
      pageA.sendCdp = async (method, params) => {
        // Hold the fill after its taint check and before the page is touched.
        if (method === "Runtime.evaluate") {
          anchorReached();
          await held;
        }
        return base(method, params);
      };
      // Which comes first once the fill is held: the evaluate waiting at the origin gate, or its script running.
      let scriptRan: () => void = () => undefined;
      const ran = new Promise<"script ran">((resolve) => {
        scriptRan = () => resolve("script ran");
      });
      pageB.evaluateHook = async () => {
        scriptRan();
        return { ok: true, value: "ran" };
      };
      const guards = (manager as unknown as { readonly guards: TabGuardStore }).guards;
      const gate = guards.withOriginGate.bind(guards);
      let gateCalls = 0;
      let evaluateAtGate: () => void = () => undefined;
      const atGate = new Promise<"waiting at gate">((resolve) => {
        evaluateAtGate = () => resolve("waiting at gate");
      });
      guards.withOriginGate = (threadKey, origin, work) => {
        gateCalls += 1;
        if (gateCalls === 2) evaluateAtGate();
        return gate(threadKey, origin, work);
      };
      const fill = manager.handleTabRequest({ id: "g-fill", threadKey: "env:p0g", request: { op: "fill_secret", tabRef: tabRefOf(openA), origin: "https://app.example", value: SECRET } });
      await reachedAnchor;
      const evaluate = manager.handleTabRequest({ id: "g-eval", threadKey: "env:p0g", request: { op: "evaluate", tabRef: tabRefOf(openB), expression: "watch()" } });
      assert.equal(await Promise.race([atGate, ran]), "waiting at gate", "the evaluate must wait for the fill holding the origin");
      assert.deepEqual(pageB.actions.filter((a) => a.startsWith("eval:")), [], "the evaluate must not run while the fill holds the origin");
      release();
      assert.equal((await fill).outcome.kind, "ok");
      assert.deepEqual((await evaluate).outcome, { kind: "refused", reason: "redaction_refused" });
      assert.deepEqual(pageB.actions.filter((a) => a.startsWith("eval:")), []);
    } finally {
      await manager.shutdown();
    }
  });

  it("(b) a filled tab whose history entry cannot be read later stays fenced", async () => {
    const guards = new TabGuardStore();
    guards.registerTab("tab-a", "env:p0h");
    guards.recordFillFence("tab-a", "https://vault.example", { loaderId: "L1", historyEntryId: 1 }, { loaderId: "L1", historyEntryId: 1 }, false);
    // The filled document comes back under a new loaderId (back/forward, bfcache) and history reads fail.
    guards.onDocumentReplaced("tab-a", { beforeLoaderId: "L1", afterLoaderId: "L2", forceCrossDoc: true });
    assert.equal(guards.isSecretFenced("tab-a", "L2", "https://vault.example", null), true);
    assert.equal(guards.isSecretFenced("tab-a", "L2", "https://vault.example"), true);
    // A readable new history entry is not the filled one.
    assert.equal(guards.isSecretFenced("tab-a", "L3", "https://vault.example", 2), false);
  });

  it("(b) entries a filled document added without a check are fenced when it is left", () => {
    const guards = new TabGuardStore();
    guards.registerTab("tab-a", "env:p0e");
    guards.recordFillFence("tab-a", "https://vault.example", { loaderId: "L1", historyEntryId: 11 }, { loaderId: "L1", historyEntryId: 11 }, false);
    // A same-document navigation the helper saw.
    guards.learnFilledEntry("tab-a", { loaderId: "L1", historyEntryId: 12 });
    guards.learnFilledEntry("tab-a", { loaderId: "L9", historyEntryId: 99 });
    // The page pushed entry 13 unseen, then navigated forward to a new document (entry 14).
    guards.onDocumentReplaced("tab-a", { beforeLoaderId: "L1", afterLoaderId: "L2", forceCrossDoc: true });
    guards.fenceEntriesLeftBehind("tab-a", { currentIndex: 4, ids: [10, 11, 12, 13, 14] });
    // Each check uses its own loaderId: a history match teaches the fence that loader.
    assert.equal(guards.isSecretFenced("tab-a", "L-13", "https://vault.example", 13), true, "unseen pushState entry");
    assert.equal(guards.isSecretFenced("tab-a", "L-12", "https://vault.example", 12), true, "seen same-document entry");
    assert.equal(guards.isSecretFenced("tab-a", "L2", "https://vault.example", 14), false, "the new document's entry");
    assert.equal(guards.isSecretFenced("tab-a", "L-99", "https://vault.example", 99), false, "another document's entry");
    assert.equal(guards.isSecretFenced("tab-a", "L-10", "https://vault.example", 10), false, "the entry before the fill");

    // Going back from a filled document fences every later entry: they may hold its pushState entries.
    const back = new TabGuardStore();
    back.registerTab("tab-b", "env:p0e");
    back.recordFillFence("tab-b", "https://vault.example", { loaderId: "M1", historyEntryId: 21 }, { loaderId: "M1", historyEntryId: 21 }, false);
    back.onDocumentReplaced("tab-b", { beforeLoaderId: "M1", afterLoaderId: "M0", forceCrossDoc: true });
    back.fenceEntriesLeftBehind("tab-b", { currentIndex: 0, ids: [20, 21, 22] });
    assert.equal(back.isSecretFenced("tab-b", "M0", "https://vault.example", 20), false);
    assert.equal(back.isSecretFenced("tab-b", "M5", "https://vault.example", 22), true);
  });

  it("(d) a ref that no longer resolves refuses before typing, so the host keeps the one-use ref", async () => {
    const { page, guards } = await freshPage("https://vault.example/login");
    const base = page.sendCdp.bind(page);
    page.sendCdp = async (method, params) => (method === "DOM.resolveNode" ? {} : base(method, params));
    const outcome = await executeTabSecretFill(ctxFor(page, guards, "d-stale"), "fill_secret", {
      origin: "https://vault.example",
      value: SECRET,
      target: { kind: "ref", elementRef: { backendNodeId: 41 } },
    });
    assert.deepEqual(outcome, { kind: "refused", reason: "stale_generation" });
    assert.ok(HOST_REFUSED_BEFORE_TYPING.has("stale_generation"));
    assert.equal(page.fillCalls.length, 0);
  });

  it("(b) an evaluate whose page changed origin while it waited at the gate does not run", async () => {
    const { manager, harness } = createManager();
    try {
      const openA = await manager.handleTabRequest({ id: "go-open-a", threadKey: "env:p0go", request: { op: "open", url: "https://app.example/login" } });
      const openB = await manager.handleTabRequest({ id: "go-open-b", threadKey: "env:p0go", request: { op: "open", url: "https://app.example/home" } });
      const pageA = harness.pages[0]!;
      const pageB = harness.pages[1]!;
      let release: () => void = () => undefined;
      const held = new Promise<void>((resolve) => {
        release = resolve;
      });
      let anchorReached: () => void = () => undefined;
      const reachedAnchor = new Promise<void>((resolve) => {
        anchorReached = resolve;
      });
      const base = pageA.sendCdp.bind(pageA);
      pageA.sendCdp = async (method, params) => {
        if (method === "Runtime.evaluate") {
          anchorReached();
          await held;
        }
        return base(method, params);
      };
      const guards = (manager as unknown as { readonly guards: TabGuardStore }).guards;
      const gate = guards.withOriginGate.bind(guards);
      let gateCalls = 0;
      let evaluateAtGate: () => void = () => undefined;
      const atGate = new Promise<void>((resolve) => {
        evaluateAtGate = resolve;
      });
      guards.withOriginGate = (threadKey, origin, work) => {
        gateCalls += 1;
        if (gateCalls === 2) evaluateAtGate();
        return gate(threadKey, origin, work);
      };
      pageB.evaluateHook = async () => ({ ok: true, value: "ran" });
      const fill = manager.handleTabRequest({ id: "go-fill", threadKey: "env:p0go", request: { op: "fill_secret", tabRef: tabRefOf(openA), origin: "https://app.example", value: SECRET } });
      await reachedAnchor;
      const evaluate = manager.handleTabRequest({ id: "go-eval", threadKey: "env:p0go", request: { op: "evaluate", tabRef: tabRefOf(openB), expression: "watch()" } });
      await atGate;
      // A page script moves tab B to another origin while its evaluate waits.
      pageB.currentUrl = "https://other.example/";
      release();
      assert.equal((await fill).outcome.kind, "ok");
      assert.deepEqual((await evaluate).outcome, { kind: "refused", reason: "stale_generation" });
      assert.deepEqual(pageB.actions.filter((a) => a.startsWith("eval:")), []);
    } finally {
      await manager.shutdown();
    }
  });

  it("(d) a refusal before the page is touched is one the host treats as nothing typed; a throw after it is uncertain", async () => {
    const scenarios: ReadonlyArray<{ readonly name: string; readonly run: () => Promise<{ outcome: unknown; page: FakePage }> }> = [
      {
        name: "deadline",
        run: async () => {
          const { page, guards } = await freshPage("https://vault.example/login");
          return { page, outcome: await executeTabSecretFill(ctxFor(page, guards, "d1", { remainingMs: () => 0 }), "fill_secret", { origin: "https://vault.example", value: SECRET }) };
        },
      },
      {
        name: "bad params",
        run: async () => {
          const { page, guards } = await freshPage("https://vault.example/login");
          return { page, outcome: await executeTabSecretFill(ctxFor(page, guards, "d2"), "fill_card", { origin: "https://vault.example", card: { number: 4111 } }) };
        },
      },
      {
        name: "origin",
        run: async () => {
          const { page, guards } = await freshPage("https://vault.example/login");
          return { page, outcome: await executeTabSecretFill(ctxFor(page, guards, "d3"), "fill_login", { origin: "https://bank.example", password: SECRET }) };
        },
      },
      {
        name: "evaluate taint",
        run: async () => {
          const { page, guards } = await freshPage("https://vault.example/login");
          guards.recordEvaluate("tab-a", "https://vault.example", page.loaderId);
          return { page, outcome: await executeTabSecretFill(ctxFor(page, guards, "d4"), "fill_secret", { origin: "https://vault.example", value: SECRET }) };
        },
      },
      {
        name: "no typed-argument channel",
        run: async () => {
          const { page, guards } = await freshPage("https://vault.example/login");
          (page as { sendCdp?: unknown }).sendCdp = undefined;
          return { page, outcome: await executeTabSecretFill(ctxFor(page, guards, "d5"), "fill_secret", { origin: "https://vault.example", value: SECRET }) };
        },
      },
    ];
    for (const { name, run } of scenarios) {
      const { outcome, page } = await run();
      const refusal = outcome as { kind?: string; reason?: string };
      assert.equal(refusal.kind, "refused", name);
      assert.ok(HOST_REFUSED_BEFORE_TYPING.has(refusal.reason ?? ""), name + ": " + String(refusal.reason));
      assert.equal(page.fillCalls.length, 0, name);
      assert.deepEqual(page.actions.filter((a) => a.startsWith("eval:")), [], name);
    }
    // The in-page function reports a throw after it touched a field as uncertain: never a refusal.
    const { page, guards } = await freshPage("https://vault.example/login");
    page.fillHook = () => ({ status: "uncertain" });
    assert.deepEqual(await executeTabSecretFill(ctxFor(page, guards, "d6"), "fill_secret", { origin: "https://vault.example", value: SECRET }), {
      kind: "unknown",
      reason: "lost_channel",
    });
  });

  const chromium = discoverBrowserExecutable();
  it.skipIf(!chromium.available)(
    "(c) real headless Chromium: an injection-shaped secret lands byte-exact through typed arguments",
    async () => {
      const expected = JSON.stringify(INJECTION_SHAPED).replace(/</g, "\\u003c");
      const server = NodeHttp.createServer((_req, res) => {
        res.setHeader("Content-Type", "text/html; charset=utf-8");
        res.end(
          "<!doctype html><html><head><title>Login</title></head><body><form><input id=\"user\" type=\"email\" /><input id=\"pw\" type=\"password\" /></form>" +
            "<script>var EXPECTED = " + expected + ";" +
            "document.getElementById('pw').addEventListener('input', function (e) {" +
            "document.title = 'len:' + e.target.value.length + ':' + (e.target.value === EXPECTED) + ':' + (typeof window.leak); });</script></body></html>",
        );
      });
      await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
      const { port } = server.address() as AddressInfo;
      const origin = "http://127.0.0.1:" + port;
      const manager = new TabManager({ allowLoopbackEgress: true });
      try {
        const opened = await manager.handleTabRequest({ id: "rc-open", threadKey: "env:rc", request: { op: "open", url: origin + "/login" } });
        const tabRef = tabRefOf(opened);
        for (const [id, target] of [["rc-fill-sel", { kind: "selector", selector: "#pw" }], ["rc-fill-none", undefined]] as const) {
          const filled = await manager.handleTabRequest({
            id,
            threadKey: "env:rc",
            request: { op: "fill_secret", tabRef, origin, value: INJECTION_SHAPED, ...(target ? { target } : {}) },
          });
          assert.equal(filled.outcome.kind, "ok", id);
          const status = await manager.handleTabRequest({ id: id + "-status", threadKey: "env:rc", request: { op: "status", tabRef } });
          assert.equal(status.outcome.kind, "ok", id);
          assert.equal((status.outcome.value as { title?: string }).title, "len:" + INJECTION_SHAPED.length + ":true:undefined", id);
        }
      } finally {
        await manager.shutdown();
        await new Promise<void>((resolve) => server.close(() => resolve()));
      }
    },
    20_000,
  );
});
