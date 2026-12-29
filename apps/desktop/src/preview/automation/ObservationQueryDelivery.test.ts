import assert from "node:assert/strict";
import { describe, it, test } from "node:test";
import { filterDraftElements, filterObservationByQuery } from "./AutomationSecretFence.ts";
import { scopeObservation, type Observation } from "./Observation.ts";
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
  it("stays in its frame for observe({ scope })", () => {
    assert.deepEqual(keys(filterDraftElements(elements, { scopeNodeId: 10, scopeFrameId: "top" })), ["top:10", "top:11"]);
    // The scope matched a node that is not observed itself and has no observed children: nothing, not another frame's.
    assert.deepEqual(filterDraftElements(elements, { scopeNodeId: 12, scopeFrameId: "top" }), []);
    assert.deepEqual(filterDraftElements(elements, { scopeNodeId: null }), []);
  });
});
