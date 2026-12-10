// observe({ query }) picks from the delivered observation: everything is masked and admitted first, so a guess at a
// cookie, a typed value or a token that only delivery masking hides never decides which elements come back.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { THREAD, harness, openTab, echoPage } from "./testing/automationPorts.test.harness.ts";

test("a query never finds an element by text that redaction or delivery masking withheld", async () => {
  const h = harness();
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
