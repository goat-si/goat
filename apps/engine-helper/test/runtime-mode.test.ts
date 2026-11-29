import assert from "node:assert/strict";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import type { RuntimeMode } from "@goat2/contracts-rs";
import type { EngineEvent, InitializeParams } from "../src/protocol.ts";
import { makeCursorAgentOptions } from "../src/engines/cursor/options.ts";
import { permissionRules } from "../src/engines/opencode/permissions.ts";
import { sessionRules } from "../src/engines/opencode2/permissions.ts";
import { museEngine } from "../src/engines/muse/index.ts";
import * as muse from "./fakes/muse-sdk.ts";

// Full access maps to each engine's widest setting as v1 does; a mode this build does not know
// (contracts RuntimeMode::Unknown) maps to the most restrictive one, never to full access.
const UNKNOWN = "future-mode" as RuntimeMode;
const params = (runtimeMode: RuntimeMode): InitializeParams => ({ protocol: 1, engine: "cursor", threadId: "t", cwd: "/tmp", resume: null, modelSelection: { instanceId: "i", model: "m" }, runtimeMode, mcp: null, instructions: null, launch: null });

test("Cursor: full access drops review and sandbox; an unknown mode is approval-required", () => {
  const full = makeCursorAgentOptions(params("full-access")).local!;
  assert.equal(full.autoReview, false); assert.equal(full.sandboxOptions?.enabled, false); assert.ok(full.settingSources?.includes("project"));
  assert.deepEqual(makeCursorAgentOptions(params(UNKNOWN)).local, makeCursorAgentOptions(params("approval-required")).local);
  const unknown = makeCursorAgentOptions(params(UNKNOWN)).local!;
  assert.equal(unknown.autoReview, true); assert.notEqual(unknown.sandboxOptions?.enabled, false); assert.ok(!unknown.settingSources?.includes("project"));
});

test("OpenCode 1.x: full access allows everything; an unknown mode is approval-required", () => {
  assert.deepEqual(permissionRules("full-access"), [{ permission: "*", pattern: "*", action: "allow" }, { permission: "external_directory", pattern: "*", action: "allow" }]);
  assert.deepEqual(permissionRules(UNKNOWN), permissionRules("approval-required"));
});

test("OpenCode 2: full access allows everything; an unknown mode is approval-required", () => {
  assert.deepEqual(sessionRules({ runtimeMode: "full-access" }, [], [], null, false)[0], { action: "*", resource: "*", effect: "allow" });
  assert.deepEqual(sessionRules({ runtimeMode: UNKNOWN }, [], [], null, false), sessionRules({ runtimeMode: "approval-required" }, [], [], null, false));
});

const museInit = (runtimeMode: RuntimeMode): InitializeParams => ({ ...params(runtimeMode), engine: "muse", modelSelection: { instanceId: "muse", model: "muse-example" } });
const museHost = (events: EngineEvent[]) => ({ emit: (event: EngineEvent) => { events.push(event); }, fail: (reason: string) => { throw new Error(reason); }, log: () => {}, now: () => "2026-01-01T00:00:00Z" });
process.env.GOAT2_ENGINE_HELPER_SDK_MUSE = fileURLToPath(new URL("./fakes/muse-sdk.ts", import.meta.url));

test("Muse: full access runs unsandboxed and unrestricted; an unknown mode asks", async () => {
  for (const [mode, widest] of [["full-access", true], [UNKNOWN, false]] as const) {
    muse.reset(); const session = await museEngine.start(museInit(mode), museHost([]));
    const start = muse.calls.find((call) => call.method === "session/start")!.params;
    assert.equal(muse.launches[0].args.includes("--disable-sandbox"), widest, mode);
    assert.equal(start.permissionProfile, widest ? ":unrestricted" : ":ask-me", mode);
    assert.equal(start.approvalMode, widest ? "allowAll" : "promptUnmatched", mode);
    await session.shutdown();
  }
});

const tick = () => new Promise<void>((resolve) => setImmediate(resolve));
const childApproval = (sessionId: string, choices: unknown[]) => muse.sendNotification("approval/requested", { sessionId, turnId: "child", subagentOrigin: { subagentId: "child" }, approvalId: "c1", currentRequirementId: { approvalId: "c1", sourceIndex: 0 }, subject: { kind: "shell", command: "ls" }, availableChoices: choices });

// v1 adapter.ts:1183-1199: Muse does not pass allowAll to workflow children, so GOAT accepts their
// approvals under full access and shows one only if accepting fails.
test("Muse full access accepts a workflow child's approval without asking", async () => {
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("full-access"), museHost(events));
  childApproval(session.engineRef, [{ choiceId: "yes", decision: "approved", scope: "once" }]); await tick(); await tick();
  assert.equal(muse.calls.findLast((call) => call.method === "approval/decide")?.params.choiceId, "yes");
  assert.deepEqual(events.filter((event) => event.type === "session_request_opened" || event.type === "request_opened" || event.type === "request_closed"), []);
  await session.shutdown();
});

test("Muse full access shows a workflow child's approval when accepting it fails", async () => {
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("full-access"), museHost(events));
  childApproval(session.engineRef, [{ choiceId: "no", decision: "denied", scope: "once" }]); await tick(); await tick();
  assert.equal(muse.calls.some((call) => call.method === "approval/decide"), false);
  assert.equal(events.filter((event) => event.type === "session_request_opened").length, 1);
  await session.shutdown();
});

test("Muse with an unknown mode shows a workflow child's approval and never accepts it", async () => {
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit(UNKNOWN), museHost(events));
  childApproval(session.engineRef, [{ choiceId: "yes", decision: "approved", scope: "once" }]); await tick(); await tick();
  assert.equal(muse.calls.some((call) => call.method === "approval/decide"), false);
  assert.equal(events.filter((event) => event.type === "session_request_opened").length, 1);
  await session.shutdown();
});

// v1 museApprovalChoices().get("accept") (protocol.ts:235-249): an "approved" choice ranked once <
// session < any other scope; a policy amendment is never "accept".
test("Muse full access accepts a child approval with v1's choice ranking", async () => {
  for (const [choices, expected] of [
    [[{ choiceId: "always", decision: "approved", scope: "localPersistent" }, { choiceId: "session", decision: "approved", scope: "session" }], "session"],
    [[{ choiceId: "persist", decision: "approved", scope: "localPersistent" }], "persist"],
  ] as const) {
    muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("full-access"), museHost(events));
    childApproval(session.engineRef, [...choices]); await tick(); await tick();
    assert.equal(muse.calls.findLast((call) => call.method === "approval/decide")?.params.choiceId, expected);
    assert.equal(events.filter((event) => event.type === "session_request_opened").length, 0);
    await session.shutdown();
  }
});

test("Muse full access shows a child approval whose only accept is a persistent policy amendment", async () => {
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("full-access"), museHost(events));
  childApproval(session.engineRef, [{ choiceId: "amend", decision: "approvedPolicyAmendment", scope: "localPersistent" }]); await tick(); await tick();
  assert.equal(muse.calls.some((call) => call.method === "approval/decide"), false);
  assert.equal(events.filter((event) => event.type === "session_request_opened").length, 1);
  await session.shutdown();
});

// v1 adapter.ts:1196-1199: a failed accept is shown only if the approval is still pending.
test("Muse full access does not show a child approval Muse resolved during a failed accept", async () => {
  muse.reset(); muse.failDecide(true); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("full-access"), museHost(events));
  childApproval(session.engineRef, [{ choiceId: "yes", decision: "approved", scope: "once" }]); await tick(); await tick();
  assert.ok(muse.calls.some((call) => call.method === "approval/decide"));
  assert.equal(events.filter((event) => event.type === "session_request_opened").length, 0);
  await session.shutdown();
});

// v1 handleRequestEvent: approval/updated republishes a pending child approval, which is accepted
// again with the same ranking; an update for an approval never seen is ignored.
test("Muse full access accepts an updated child approval and ignores unknown updates", async () => {
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("full-access"), museHost(events));
  const update = (approvalId: string) => muse.sendNotification("approval/updated", { sessionId: session.engineRef, turnId: "child", subagentOrigin: { subagentId: "child" }, approvalId, currentRequirementId: { approvalId, sourceIndex: 1 }, subject: { kind: "shell", command: "ls" }, availableChoices: [{ choiceId: "always", decision: "approved", scope: "localPersistent" }, { choiceId: "session-2", decision: "approved", scope: "session" }] });
  update("never-requested"); await tick(); await tick();
  assert.equal(muse.calls.some((call) => call.method === "approval/decide"), false);
  // Requested with no accept choice, so shown (v1 fallback); the update offers one and is accepted.
  childApproval(session.engineRef, []); await tick(); await tick();
  assert.equal(events.filter((event) => event.type === "session_request_opened").length, 1);
  update("c1"); await tick(); await tick();
  assert.equal(muse.calls.findLast((call) => call.method === "approval/decide")?.params.choiceId, "session-2");
  assert.equal(events.filter((event) => event.type === "session_request_opened").length, 1);
  const shownKey = events.find((event) => event.type === "session_request_opened")!;
  assert.ok(shownKey.type === "session_request_opened" && events.some((event) => event.type === "request_closed" && event.key === shownKey.key));
  await session.shutdown();
});

const childEvent = (sessionId: string, method: string, sourceIndex: number, choices: unknown[], command = "ls") => muse.sendNotification(method, { sessionId, turnId: "child", subagentOrigin: { subagentId: "child" }, approvalId: "c1", currentRequirementId: { approvalId: "c1", sourceIndex }, subject: { kind: "shell", command }, availableChoices: choices });
const accept = [{ choiceId: "yes", decision: "approved", scope: "once" }];

// Request keys are opaque handles GOAT makes; they carry no engine text (no native ID).
const OPAQUE = /^(approval|question):[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
/** The request sequence with keys named K1, K2... in order of appearance; every key and item ID is opaque. */
function requestLog(events: EngineEvent[]) {
  const names = new Map<string, string>();
  const name = (key: string) => { assert.match(key, OPAQUE); if (!names.has(key)) names.set(key, "K" + (names.size + 1)); return names.get(key)!; };
  const log = events.flatMap((event) => {
    if (event.type === "session_request_opened" || event.type === "request_opened") {
      assert.equal(event.itemId, "request:" + event.key);
      return [["open", name(event.key), event.summary]];
    }
    return event.type === "request_closed" ? [["close", name(event.key)]] : [];
  });
  return { log, keys: [...names.keys()] };
}
const nativeApproval = (sessionId: string, method: string, approvalId: string, sourceIndex: number, command: string) => muse.sendNotification(method, { sessionId, turnId: "child", subagentOrigin: { subagentId: "child" }, approvalId, currentRequirementId: { approvalId, sourceIndex }, subject: { kind: "shell", command }, availableChoices: [{ choiceId: "yes", decision: "approved", scope: "once" }] });
const lastDecide = () => muse.calls.findLast((call) => call.method === "approval/decide")?.params;

// v1 adapter.ts:1196-1199 shows a failed accept only if the pending entry is still the same one:
// an accept a newer update superseded opens nothing.
test("Muse full access does not show a failed child accept that an update superseded", async () => {
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("full-access"), museHost(events));
  muse.onDecide(async (params, emit) => {
    if (params.requirementId.sourceIndex === 0) throw new Error("stale requirement");
    setImmediate(() => emit("approval/resolved", { sessionId: session.engineRef, approvalId: params.approvalId }));
  });
  childEvent(session.engineRef, "approval/requested", 0, accept);
  childEvent(session.engineRef, "approval/updated", 1, accept);
  for (let n = 0; n < 4; n++) await tick();
  assert.deepEqual(events.filter((event) => event.type === "session_request_opened" || event.type === "request_closed"), []);
  await session.shutdown();
});

// Muse resolved the approval, but its notice waits behind a turn still being admitted: the
// failed accept must not show it.
test("Muse full access does not show a failed child accept whose resolution is queued", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("full-access"), museHost(events));
  const decided = Promise.withResolvers<void>(), release = Promise.withResolvers<void>();
  muse.onDecide(async (params, emit) => {
    decided.resolve(); await release.promise;
    emit("approval/resolved", { sessionId: session.engineRef, approvalId: params.approvalId });
    throw new Error("decide reply lost");
  });
  childEvent(session.engineRef, "approval/requested", 0, accept);
  await decided.promise;
  void session.startTurn([{ inputId: "i", text: "start-stall", attachments: [] }], { modelSelection: museInit("full-access").modelSelection, runtimeMode: "full-access" });
  await tick();
  release.resolve();
  for (let n = 0; n < 4; n++) await tick();
  assert.deepEqual(events.filter((event) => event.type === "session_request_opened"), []);
  await session.shutdown();
  t.mock.timers.reset();
});

// v1 re-shows a shown request on each update (showRequest when previous.shown): when the re-accept
// of an updated, shown child approval fails, the visible request and the answer both use the new
// requirement.
test("Muse full access re-shows an updated child approval under a new handle when accepting the update fails", async () => {
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("full-access"), museHost(events));
  const deny = [{ choiceId: "no", decision: "denied", scope: "once" }];
  childEvent(session.engineRef, "approval/requested", 0, deny, "ls"); await tick(); await tick();
  childEvent(session.engineRef, "approval/updated", 1, deny, "rm -rf build"); await tick(); await tick();
  // The host drops a second open under a key it already shows, so a new requirement revision is
  // a new handle: close the old one first, then open the new one with the new content.
  const { log, keys: [old, current] } = requestLog(events);
  assert.deepEqual(log, [["open", "K1", "ls"], ["close", "K1"], ["open", "K2", "rm -rf build"]]);
  const latest = events.findLast((event) => event.type === "session_request_opened")!;
  assert.ok(latest.type === "session_request_opened" && JSON.stringify(latest.item).includes("rm -rf build"));
  // An answer to the superseded handle never decides the newer requirement and closes cleanly.
  await session.answerRequest(old!, { outcome: "decline" });
  assert.equal(lastDecide(), undefined);
  assert.ok(events.at(-1)?.type === "request_closed" && (events.at(-1) as { key: string }).key === old);
  await session.answerRequest(current!, { outcome: "decline" });
  assert.deepEqual(lastDecide()?.requirementId, { approvalId: "c1", sourceIndex: 1 });
  await session.shutdown();
});

// The same rule for an approval shown under approval-required.
test("Muse shows an updated approval under a new handle and closes the old one", async () => {
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("approval-required"), museHost(events));
  childEvent(session.engineRef, "approval/requested", 0, accept, "ls"); await tick();
  childEvent(session.engineRef, "approval/updated", 1, accept, "rm -rf build"); await tick();
  const { log, keys: [old, current] } = requestLog(events);
  assert.deepEqual(log, [["open", "K1", "ls"], ["close", "K1"], ["open", "K2", "rm -rf build"]]);
  await session.answerRequest(old!, { outcome: "accept" });
  assert.equal(lastDecide(), undefined);
  // Muse resolving the approval closes the handle that is shown now.
  muse.sendNotification("approval/resolved", { sessionId: session.engineRef, approvalId: "c1" }); await tick();
  assert.ok(events.at(-1)?.type === "request_closed" && (events.at(-1) as { key: string }).key === current);
  await session.shutdown();
});

// A queued approval/updated (behind a turn being admitted) supersedes a failing earlier accept too.
test("Muse full access does not show a failed child accept whose update is queued", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("full-access"), museHost(events));
  const decided = Promise.withResolvers<void>(), release = Promise.withResolvers<void>();
  muse.onDecide(async () => { decided.resolve(); await release.promise; throw new Error("stale requirement"); });
  childEvent(session.engineRef, "approval/requested", 0, accept);
  await decided.promise;
  void session.startTurn([{ inputId: "i", text: "start-stall", attachments: [] }], { modelSelection: museInit("full-access").modelSelection, runtimeMode: "full-access" });
  await tick();
  childEvent(session.engineRef, "approval/updated", 1, accept);
  release.resolve();
  for (let n = 0; n < 4; n++) await tick();
  assert.deepEqual(events.filter((event) => event.type === "session_request_opened"), []);
  await session.shutdown();
  t.mock.timers.reset();
});

// Native IDs are arbitrary engine text: no key or request item ID contains any of them, revisions
// of one request never share a handle with another request, and each handle answers its own one.
test("Muse request handles carry no native ID and never collide", async () => {
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("approval-required"), museHost(events));
  nativeApproval(session.engineRef, "approval/requested", "x#r2", 0, "ls"); await tick();
  nativeApproval(session.engineRef, "approval/requested", "x", 0, "cat"); await tick();
  nativeApproval(session.engineRef, "approval/updated", "x", 1, "rm -rf build"); await tick();
  for (const id of ["a:b", "50%", "h#1"]) { nativeApproval(session.engineRef, "approval/requested", id, 0, "echo " + id); await tick(); }
  muse.sendNotification("userInput/requested", { sessionId: session.engineRef, turnId: "other", userInputId: "q#r2", questions: [{ id: "q", question: "Pick", options: [{ label: "A" }], selection: { mode: "single" } }] }); await tick();
  const { log, keys } = requestLog(events);
  assert.deepEqual(log, [
    ["open", "K1", "ls"], ["open", "K2", "cat"], ["close", "K2"], ["open", "K3", "rm -rf build"],
    ["open", "K4", "echo a:b"], ["open", "K5", "echo 50%"], ["open", "K6", "echo h#1"], ["open", "K7", "Muse asks a question"],
  ]);
  for (const [index, approvalId, sourceIndex] of [[0, "x#r2", 0], [2, "x", 1], [3, "a:b", 0], [4, "50%", 0], [5, "h#1", 0]] as const) {
    await session.answerRequest(keys[index]!, { outcome: "accept" });
    assert.deepEqual([lastDecide()?.approvalId, lastDecide()?.requirementId.sourceIndex], [approvalId, sourceIndex], approvalId);
  }
  await session.shutdown();
});

// A native ID equal to a configured secret, or one that only encoding would hide, stays out of
// every emitted key and item ID: redaction cannot change a key, so the shown handle still answers.
test("Muse request handles stay answerable when a native ID is a secret", async () => {
  const secret = "secret-approval-id-1234";
  muse.reset(); const events: EngineEvent[] = [];
  const session = await museEngine.start({ ...museInit("approval-required"), launch: { env: { MUSE_API_KEY: secret, OTHER_TOKEN: "pass#1234" } } }, museHost(events));
  nativeApproval(session.engineRef, "approval/requested", secret, 0, "ls"); await tick();
  nativeApproval(session.engineRef, "approval/requested", "pass#1234", 0, "cat"); await tick();
  const { log, keys } = requestLog(events);
  assert.deepEqual(log, [["open", "K1", "ls"], ["open", "K2", "cat"]]);
  const shown = JSON.stringify(events.map((event) => "key" in event ? [event.key, "itemId" in event ? event.itemId : null] : null));
  for (const part of [secret, "pass", "%23", "[redacted]"]) assert.ok(!shown.includes(part), part + " in " + shown);
  await session.answerRequest(keys[0]!, { outcome: "accept" });
  assert.equal(lastDecide()?.approvalId, secret);
  assert.ok(events.some((event) => event.type === "request_closed" && event.key === keys[0]));
  await session.answerRequest(keys[1]!, { outcome: "accept" });
  assert.equal(lastDecide()?.approvalId, "pass#1234");
  await session.shutdown();
});

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
const lastAnswer = () => muse.calls.findLast((call) => call.method === "userInput/answer")?.params;
const nativeQuestion = (sessionId: string, userInputId: string, questions: unknown[]) => muse.sendNotification("userInput/requested", { sessionId, turnId: "other", userInputId, questions });

// Values GOAT generates (request keys, request item IDs, question IDs, option values) carry no
// engine text and are never redacted, even when a configured secret matches part of them.
test("Muse never redacts GOAT-generated keys, item IDs, question IDs or option values", async (t) => {
  let n = 0;
  t.mock.method(globalThis.crypto, "randomUUID", () => String(n++).padStart(8, "0") + "-2222-4333-8444-555555555555");
  muse.reset(); const events: EngineEvent[] = [];
  const session = await museEngine.start({ ...museInit("approval-required"), launch: { env: { A_TOKEN: "approval", B_SECRET: "question", C_PASSWORD: "request", D_API_KEY: "2222-4333" } } }, museHost(events));
  nativeApproval(session.engineRef, "approval/requested", "c1", 0, "ls"); await tick();
  nativeQuestion(session.engineRef, "u1", [{ id: "q-native", question: "Pick", options: [{ label: "blue" }], selection: { mode: "single" } }]); await tick();
  const { log, keys } = requestLog(events);
  assert.deepEqual(log, [["open", "K1", "ls"], ["open", "K2", "Muse asks a question"]]);
  const card = events.find((event) => event.type === "session_request_opened" && event.key === keys[1]);
  const question = card?.type === "session_request_opened" ? (card.item as { requestId: string; questions: Array<{ id: string; options: Array<{ value?: string }> }> }) : undefined;
  assert.equal(question?.requestId, keys[1]);
  assert.match(question!.questions[0]!.id, UUID); assert.match(question!.questions[0]!.options[0]!.value!, UUID);
  await session.answerRequest(keys[0]!, { outcome: "accept" });
  assert.equal(lastDecide()?.approvalId, "c1");
  await session.answerRequest(keys[1]!, { outcome: "answered", answers: { [question!.questions[0]!.id]: question!.questions[0]!.options[0]!.value! } });
  assert.deepEqual(lastAnswer()?.answers, [{ questionId: "q-native", selectedLabel: "blue" }]);
  // An answer for a key that is not a known handle decides nothing and is closed cleanly.
  const before = muse.calls.length;
  await session.answerRequest("approval:[redacted]", { outcome: "accept" });
  assert.equal(muse.calls.length, before);
  assert.ok(events.at(-1)?.type === "request_closed" && (events.at(-1) as { key: string }).key === "approval:[redacted]");
  await session.shutdown();
});

// A native question or option ID equal to a configured secret is shown redacted, so questions
// and options are shown and answered by IDs GOAT makes and mapped back to Muse's own.
test("Muse question and option IDs are GOAT's, so answers work when Muse's own IDs are secrets", async () => {
  muse.reset(); const events: EngineEvent[] = [];
  const session = await museEngine.start({ ...museInit("approval-required"), launch: { env: { Q_TOKEN: "qid-secret-1", O_TOKEN: "opt-secret-1" } } }, museHost(events));
  nativeQuestion(session.engineRef, "u1", [
    { id: "qid-secret-1", question: "Pick", options: [{ label: "opt-secret-1" }, { label: "plain" }], selection: { mode: "single" } },
    { id: "a:b%#", question: "More", options: [{ label: "x:y" }, { label: "50%" }, { label: "h#1" }], selection: { mode: "multiple" } },
  ]); await tick();
  const card = events.find((event) => event.type === "session_request_opened");
  assert.ok(card?.type === "session_request_opened");
  const shown = card.item as { questions: Array<{ id: string; options: Array<{ label: string; value?: string }> }> };
  for (const q of shown.questions) { assert.match(q.id, UUID); for (const o of q.options) assert.match(o.value!, UUID); }
  assert.ok(!JSON.stringify(events).includes("qid-secret-1") && !JSON.stringify(events).includes("opt-secret-1"));
  const [first, second] = shown.questions;
  await session.answerRequest(card.key, { outcome: "answered", answers: { [first!.id]: first!.options[0]!.value!, [second!.id]: [second!.options[0]!.value!, second!.options[2]!.value!] } });
  assert.deepEqual([lastAnswer()?.userInputId, lastAnswer()?.answers], ["u1", [{ questionId: "qid-secret-1", selectedLabel: "opt-secret-1" }, { questionId: "a:b%#", selectedLabels: ["x:y", "h#1"] }]]);
  await session.shutdown();
});

// A held wake is offered under a GOAT handle: a Muse wake turn ID equal to a configured secret
// is never the key, so redaction cannot break starting the continuation.
test("Muse offers a held wake under a GOAT handle that redaction cannot change", async () => {
  muse.reset(); const events: EngineEvent[] = [];
  const session = await museEngine.start({ ...museInit("approval-required"), launch: { env: { W_TOKEN: "wake-secret-1" } } }, museHost(events));
  muse.sendNotification("turn/started", { sessionId: session.engineRef, turnId: "wake-secret-1" });
  muse.sendNotification("turn/completed", { sessionId: session.engineRef, turnId: "wake-secret-1", terminal: "completed" });
  const offer = events.find((event) => event.type === "continuation_requested");
  assert.ok(offer?.type === "continuation_requested");
  assert.match(offer.key, /^continuation:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);
  assert.equal(offer.text, "Background work completed");
  const started = await session.startContinuation!(offer.key, [], { modelSelection: museInit("approval-required").modelSelection, runtimeMode: "approval-required" });
  assert.equal(started.status, "accepted");
  await tick(); await tick();
  // The continuation's turn ID is GOAT's too, so it matches the start reply and is not redacted.
  assert.ok(started.status === "accepted" && !started.turnId.includes("wake-secret") && started.turnId !== "[redacted]");
  assert.ok(events.some((event) => event.type === "turn_finished" && started.status === "accepted" && event.turnId === started.turnId));
  await session.shutdown();
});

// Redaction skips only the helper's own envelope fields at their known paths, never a field name:
// a "type", "kind", "status" or "id" anywhere inside Muse's payloads is redacted like any other.
test("Muse redacts engine payload fields named type, kind, status or id at any depth", async () => {
  muse.reset(); const events: EngineEvent[] = []; const s = "secretXYZ1";
  const session = await museEngine.start({ ...museInit("approval-required"), launch: { env: { T_TOKEN: s, A_TOKEN: "approval", B_SECRET: "question", C_PASSWORD: "request" } } }, museHost(events));
  const turn = await session.startTurn([{ inputId: "i", text: "hold", attachments: [] }], { modelSelection: museInit("approval-required").modelSelection, runtimeMode: "approval-required" });
  assert.equal(turn.status, "accepted"); if (turn.status !== "accepted") throw new Error("not started"); await tick();
  const native = muse.calls.findLast((call) => call.method === "turn/start")!.options.commandId as string;
  const args = { type: s, normal: s, nested: { kind: s, status: s, deeper: [{ id: s, type: { status: s } }] } };
  muse.sendNotification("item/completed", { sessionId: session.engineRef, turnId: native, item: { itemId: "t1", turnId: native, kind: "toolCall", tool: "custom_tool", args: JSON.stringify(args), revision: 1, status: "completed", result: { summary: s } } });
  muse.sendNotification("item/completed", { sessionId: session.engineRef, turnId: native, item: { itemId: "s1", turnId: native, kind: "subagent", subagentId: s, objective: s, revision: 1, status: "completed", result: { summary: s } } });
  await tick();
  assert.ok(!JSON.stringify(events).includes(s), JSON.stringify(events));
  const tool = events.find((event) => event.type === "item_completed" && event.item.type === "dynamic_tool");
  assert.ok(tool?.type === "item_completed" && tool.item.type === "dynamic_tool" && tool.item.status === "completed");
  const input = (tool.item as unknown as { input: typeof args }).input;
  assert.deepEqual(input, { type: "[redacted]", normal: "[redacted]", nested: { kind: "[redacted]", status: "[redacted]", deeper: [{ id: "[redacted]", type: { status: "[redacted]" } }] } });
  assert.ok(events.some((event) => event.type === "item_completed" && event.item.type === "subagent" && event.item.status === "completed"));
  // GOAT's own envelope and handles are untouched by the secrets "approval", "question", "request".
  nativeApproval(session.engineRef, "approval/requested", "c1", 0, "ls"); await tick();
  const { log, keys } = requestLog(events);
  assert.deepEqual(log, [["open", "K1", "ls"]]);
  await session.answerRequest(keys[0]!, { outcome: "accept" });
  assert.equal(lastDecide()?.approvalId, "c1");
  await session.shutdown();
});

// A continuation turn is GOAT's turn ID towards the host and Muse's wake turn ID towards Muse:
// steering and interrupting it use Muse's, and an accepted steer is settled before the turn ends.
test("Muse steers and interrupts a continuation turn by Muse's own turn ID", async () => {
  muse.reset(); const events: EngineEvent[] = []; const session = await museEngine.start(museInit("approval-required"), museHost(events));
  muse.sendNotification("turn/started", { sessionId: session.engineRef, turnId: "w1" });
  const offer = events.find((event) => event.type === "continuation_requested");
  assert.ok(offer?.type === "continuation_requested");
  const started = await session.startContinuation!(offer.key, [], { modelSelection: museInit("approval-required").modelSelection, runtimeMode: "approval-required" });
  assert.ok(started.status === "accepted"); await tick(); await tick();
  const steered = await session.steer(started.turnId, [{ inputId: "s1", text: "more", attachments: [] }]);
  assert.equal(steered.status, "accepted");
  assert.equal(muse.calls.findLast((call) => call.method === "turn/steer")?.params.expectedTurnId, "w1");
  await session.interrupt(started.turnId);
  assert.equal(muse.calls.findLast((call) => call.method === "turn/interrupt")?.params.turnId, "w1");
  const settled = events.findIndex((event) => event.type === "steer_updated" && event.turnId === started.turnId && event.status.type === "completed");
  const ended = events.findIndex((event) => event.type === "turn_finished" && event.turnId === started.turnId);
  assert.ok(settled >= 0 && ended > settled, JSON.stringify(events.slice(-4)));
  await session.shutdown();
});
