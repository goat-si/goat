import assert from "node:assert/strict";
import { describe, it, test } from "node:test";
import { findByRoleSelector, parseRoleSelector } from "../../screen/ScreenTabVerify.ts";
import { filterObservationByQuery } from "./AutomationSecretFence.ts";
import { DEFAULT_OBSERVATION_LIMITS, scopeObservation, type Observation, type ObservationDraft } from "./Observation.ts";
import { maskThenFilter, nodesUnder } from "./observationDelivery.ts";
import type { DomSnapshot } from "./ObservationDraftBuilder.ts";
import { THREAD, harness, openTab, echoPage } from "./testing/automationPorts.test.harness.ts";

test("a query never finds an element by text that redaction or delivery masking withheld", async (t) => {
  const h = harness();
  t.after(() => h.ports.destroy());
  const port = h.ports.portFor(THREAD);
  const { ref } = await openTab(h, port);
  const page = echoPage("Zq8Wn4Tr6");
  page.snapshot.strings[13] = "token ghp_ABCDEFGHIJ end";
  h.setSources(page);
  const texts = async (query: { text?: string; role?: string; name?: string }) => {
    const observed = await port.observe(ref, { query });
    assert.ok(!("kind" in observed), JSON.stringify(observed));
    return observed.elements.map((each) => each.text ?? each.name ?? each.omitted ?? "");
  };
  assert.deepEqual(await texts({ text: "Zq8W" }), [], "the typed value");
  assert.deepEqual(await texts({ text: "ghp_ABC" }), [], "a token only delivery projection masks");
  assert.deepEqual(await texts({ text: "ABCDEFGHIJ" }), []);
  const token = await texts({ text: "token" });
  assert.equal(token.length, 1);
  assert.ok(!token[0]?.includes("ghp_ABCDEFGHIJ"), token[0]);
  assert.deepEqual(await texts({ role: "heading", name: "sign" }), ["Sign in"]);
  const sensitive = await port.observe(ref, { query: { role: "textbox" } });
  assert.ok(!("kind" in sensitive));
  assert.ok(sensitive.elements.every((each) => each.role.includes("textbox")));
});

test("a narrower read still masks half of a secret whose other half it leaves out", async (t) => {
  const h = harness();
  t.after(() => h.ports.destroy());
  const port = h.ports.portFor(THREAD);
  const { ref } = await openTab(h, port);
  const page = echoPage("zebrafish");
  page.ax = [{ backendDOMNodeId: 3, role: { value: "button" }, name: { value: "zebra" } }];
  page.snapshot.strings.splice(8, 2, "zebra", "fish");
  h.setSources(page);
  for (const options of [{}, { interactiveOnly: true }]) {
    const observed = await port.observe(ref, options);
    assert.ok(!("kind" in observed), JSON.stringify(observed));
    assert.equal(observed.elements.find((each) => each.role === "button")?.name, "[REDACTED]", JSON.stringify(options));
  }
});

test("name and text match the redacted observation only, so a guess at a secret never matches", () => {
  const finalized = {
    elements: [
      { role: "button", name: "Save", text: "Changes" },
      { role: "generic", text: "token [REDACTED]" },
      { role: "textbox", omitted: "sensitive" },
    ],
  };
  const texts = (query: { text?: string; name?: string }) => filterObservationByQuery(finalized, query).elements.map((e) => e.text ?? e.omitted ?? "");
  assert.deepEqual(texts({ text: "e chang", name: "sav" }), ["Changes"]);
  assert.deepEqual(texts({ text: "token" }), ["token [REDACTED]"]);
  assert.deepEqual(texts({ text: "s3cr" }), [], "a substring of the redacted value finds nothing");
  assert.deepEqual(texts({ name: "save" }), ["Changes"]);
  assert.equal(filterObservationByQuery(finalized, undefined), finalized);
  assert.deepEqual(filterObservationByQuery(finalized, { role: "TEXT" }).elements.map((e) => e.role), ["textbox"], "a role-only query keeps withheld elements of that role");
});

describe("the subtree of one node", () => {
  // Backend node ids repeat across processes: 10 is a menu in the tab and a card in the cross-process frame.
  const elements = [
    { frameId: "top", backendNodeId: 10, parentBackendNodeId: null, role: "menu" },
    { frameId: "top", backendNodeId: 11, parentBackendNodeId: 10, role: "menuitem", name: "Ours" },
    { frameId: "embed", backendNodeId: 10, parentBackendNodeId: null, role: "group" },
    { frameId: "embed", backendNodeId: 12, parentBackendNodeId: 10, role: "button", name: "Theirs" },
    { frameId: "embed", backendNodeId: 11, parentBackendNodeId: 12, role: "text", text: "Theirs too" },
  ];
  const keys = (list: ReadonlyArray<{ frameId: string; backendNodeId: number }>) => list.map((el) => `${el.frameId}:${el.backendNodeId}`);
  it("stays in its frame for observe({ rootRef })", () => {
    const observation = { elements, frames: [{ frameId: "top", parentFrameId: null }, { frameId: "embed", parentFrameId: "top" }] } as unknown as Observation;
    const own = scopeObservation(observation, { rootBackendNodeId: 10 });
    assert.deepEqual(keys(own.elements), ["top:10", "top:11"]);
    assert.deepEqual(own.frames.map((frame) => frame.frameId), ["top"]);
    assert.deepEqual(keys(scopeObservation(observation, { rootBackendNodeId: 10, frameId: "embed" }).elements), ["embed:10", "embed:12", "embed:11"]);
    assert.deepEqual(keys(scopeObservation(observation, { rootBackendNodeId: 12 }).elements), ["embed:12", "embed:11"]);
    assert.deepEqual(scopeObservation(observation, { rootBackendNodeId: 99 }).elements, []);
  });
  it("holds nodes the observation does not show for observe({ scope })", () => {
    const snapshot = { strings: [], documents: [{ nodes: { backendNodeId: [1, 2, 3, 4, 5], parentIndex: [-1, 0, 1, 2, 0] } }] } as unknown as DomSnapshot;
    assert.deepEqual([...nodesUnder(snapshot, 2)], [2, 3, 4]);
    assert.deepEqual([...nodesUnder(snapshot, 9), ...nodesUnder(snapshot, null)], []);
    const draft = { frames: [{ frameId: "top", parentFrameId: null }, { frameId: "embed", parentFrameId: "top" }], elements, title: "", url: "" } as unknown as ObservationDraft;
    const same = { maskDynamic: (text: string) => text, redactText: (text: string) => text, replacement: "[REDACTED]", lookahead: 0 };
    assert.deepEqual(keys(maskThenFilter(draft, same, DEFAULT_OBSERVATION_LIMITS, { scope: new Set([10, 11]) }).elements), ["top:10", "top:11"]);
  });
});

test("a read says how many rows the shared text budget left whole, also after rows are taken out of it", () => {
  const row = (id: number, name: string) => ({ frameId: "top", backendNodeId: id, parentBackendNodeId: null, role: "button", name });
  const long = "x".repeat(DEFAULT_OBSERVATION_LIMITS.maxNameChars + 5);
  const draft = { frames: [{ frameId: "top", parentFrameId: null }], elements: [row(1, long), row(2, "Save"), row(3, "Save all"), row(4, "Close")], title: "", url: "" } as unknown as ObservationDraft;
  const same = { maskDynamic: (text: string) => text, redactText: (text: string) => text, replacement: "[REDACTED]", lookahead: 0 };
  const read = (maxTextChars: number) => maskThenFilter(draft, same, { ...DEFAULT_OBSERVATION_LIMITS, maxTextChars }, {});
  // The first name is cut by its own limit, which every read does the same way.
  assert.equal(read(100_000).wholeElements, 4);
  const cut = read(DEFAULT_OBSERVATION_LIMITS.maxNameChars + "…[truncated]Save+".length);
  assert.deepEqual([cut.wholeElements, cut.truncated, cut.elements[2]?.name], [2, true, "S…[truncated]"]);
  assert.equal(filterObservationByQuery(cut, { name: "save" }).wholeElements, 1);
  assert.equal(filterObservationByQuery(cut, { name: "s…" }).wholeElements, 0, "the cut row alone");
  assert.equal(scopeObservation(cut, { rootBackendNodeId: 3 }).wholeElements, 0);
  assert.equal(scopeObservation(cut, { rootBackendNodeId: 2 }).wholeElements, 1);
});

test("B5.3: unified parseRoleSelector and findByRoleSelector support substring default, NFC normalization, exact, and RegExp", () => {
  const obs = {
    version: 1, ref: { threadId: "local:b5", tabId: "tab-b5", generation: 1 }, surfaceGeneration: 1, url: "https://app.example/", title: "App", frames: [],
    elements: [
      { frameId: "F0", backendNodeId: 10, parentBackendNodeId: null, role: "button", name: "Submit Order #42" },
      { frameId: "F0", backendNodeId: 11, parentBackendNodeId: null, role: "button", name: "한글 저장" },
    ],
    truncated: false,
    omitted: { total: 0, byReason: {} },
    limits: { maxElements: 100, maxTextChars: 1000, maxFrames: 10, maxSelected: 10, maxNameChars: 100, maxRunChars: 100, maxUrlChars: 100 },
  } as Observation;

  for (const [query, id] of [
    ['"submit order"', 10], ['"Submit Order" s', null], ['"Submit Order #42" s', 10],
    ["/order #\\d+$/i", 10], [JSON.stringify("한글 저장".normalize("NFD")), 11],
    ["/(?:submit|confirm)\\s+order\\s+(?<num>#\\d+)/i", 10],
  ] as const) {
    const selector = parseRoleSelector(`role=button[name=${query}]`);
    assert.ok(selector, query);
    const match = findByRoleSelector(obs, selector);
    if (id === null) assert.equal(match, null);
    else assert.equal(match?.backendNodeId, id, query);
  }
  for (const pattern of ["a{1,100}", "(?=a)a", "(a)\\1", "(a{64}){64}", "((((((?:){64}){64}){64}){64}){64}){64}"]) {
    assert.equal(parseRoleSelector(`role=button[name=/${pattern}/]`), null, pattern);
  }
  // Linear-time Thompson NFA evaluates all classical & flat ReDoS patterns on 1024-char adversarial input without backtracking
  const hostileObs = {
    ...obs,
    elements: [{ frameId: "F0", backendNodeId: 99, parentBackendNodeId: null, role: "button", name: `${"a".repeat(1023)}!` }],
  } as Observation;
  for (const pat of ["/(a+)+$/", "/^((a|a))+$/", "/a+a+a+a+a+a+a+a+b/", "/.*a.*a.*a.*a.*a.*a.*b/"]) {
    const parsed = parseRoleSelector(`role=button[name=${pat}]`);
    assert.ok(parsed, `linear NFA should accept regular pattern ${pat}`);
    assert.equal(findByRoleSelector(hostileObs, parsed), null);
  }
  // Astral Unicode literal under /u flag matches surrogate-pair emoji
  const emojiObs = {
    ...obs,
    elements: [{ frameId: "F0", backendNodeId: 77, parentBackendNodeId: null, role: "button", name: "Send 😀 now" }],
  } as Observation;
  const emojiRe = parseRoleSelector("role=button[name=/😀/u]");
  assert.ok(emojiRe);
  assert.equal(findByRoleSelector(emojiObs, emojiRe)?.backendNodeId, 77);
});
