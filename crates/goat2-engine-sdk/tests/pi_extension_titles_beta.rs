//! The beta a Claude request needs for thinking titles, added by the real embedded extension
//! (executed by Node, with stubs only for Pi's external runtime packages).

use std::path::PathBuf;
use std::process::Command;

#[test]
fn a_payload_that_asks_for_titles_carries_the_beta_and_every_other_stays_as_it_is() {
    let extension = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/pi/pi-goat-mcp-extension.ts")
        .canonicalize()
        .expect("pi-goat-mcp-extension.ts exists");
    let script = r#"
import assert from "node:assert/strict";
import * as module from "node:module";
import { pathToFileURL } from "node:url";

module.registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === "@earendil-works/pi-coding-agent" || specifier === "typebox") {
      return { shortCircuit: true, url: `stub:///${specifier}` };
    }
    return nextResolve(specifier, context);
  },
  load(url, context, nextLoad) {
    if (url === "stub:///@earendil-works/pi-coding-agent") {
      return { shortCircuit: true, format: "module", source: "export function stripFrontmatter(s) { return s; }" };
    }
    if (url === "stub:///typebox") {
      return { shortCircuit: true, format: "module", source: "export const Type = { Object: () => ({}), Unsafe: (v) => v };" };
    }
    return nextLoad(url, context);
  },
});
for (const name of Object.keys(process.env)) if (name.startsWith("GOAT_")) delete process.env[name];
const { default: extension } = await import(pathToFileURL(process.env.EXT_PATH).href);
const handlers = [];
const pi = new Proxy({}, {
  get: (_, key) => key === "on"
    ? (event, handler) => { if (event === "before_provider_request") handlers.push(handler); }
    : key === "getAllTools" || key === "getCommands" ? () => [] : () => {},
});
await extension(pi);
assert.equal(handlers.length, 1);
const send = (payload) => handlers[0]({ payload }, { model: { provider: "anthropic" } });
const BETA = "thinking-display-titles-2026-12-01";
const titles = { type: "adaptive", display: "titles" };

assert.deepEqual(send({ thinking: titles }).betas, [BETA]);
const payload = { model: "m", thinking: titles, betas: ["a-1", "b-2"] };
assert.deepEqual(send(payload), { model: "m", thinking: titles, betas: ["a-1", "b-2", BETA] });
assert.deepEqual(payload.betas, ["a-1", "b-2"], "Pi's own payload is not changed in place");
assert.equal(send({ thinking: titles, betas: [BETA] }), undefined, "added once");
for (const other of [
  {}, { thinking: { type: "adaptive" } }, { thinking: { display: "summarized" }, betas: ["a-1"] },
  { thinking: "titles" }, { thinking: null }, null, [],
]) assert.equal(send(other), undefined, JSON.stringify(other));
"#;
    let output = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .env("EXT_PATH", &extension)
        .output()
        .expect("node runs");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
