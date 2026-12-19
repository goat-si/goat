import { describe, expect, it } from "vitest";
import type { GenUiCardSpec } from "@goat2/contracts-rs";
import {
  createGenUiCardState,
  evaluateGenUiBindings,
  parseGenUiCard,
  reduceGenUiCardState,
  resolveGenUiIntent,
  validateGenUiRelativePath,
} from "./index.ts";

declare const TextEncoder: new () => { encode(input: string): Uint8Array };

function buildFullCard(): GenUiCardSpec {
  return {
    version: 1,
    cardId: "release-gate",
    title: "Release Gate",
    subtitle: "Declarative zero-egress card",
    dismissible: true,
    initialState: {
      env: "staging",
      retries: 2,
      approved: true,
      notes: "Ready for canary",
      activeTab: "controls",
    },
    bindings: [
      { kind: "value", nodeId: "inp-notes", stateKey: "notes", defaultValue: "" },
      { kind: "visibility", nodeId: "cal-note", stateKey: "approved", op: "truthy" },
      { kind: "disabled", nodeId: "btn-send", stateKey: "approved", op: "falsy" },
      { kind: "text_template", nodeId: "txt-summary", template: "Env {{env}} (retries={{retries}}, total={{total}})" },
      { kind: "computed", targetKey: "total", op: "sum", sourceKeys: ["retries"] },
    ],
    intents: {
      send: { kind: "send_prompt", promptTemplate: "Deploy to {{env}} with {{retries}} retries: {{notes}}" },
      submit: { kind: "submit_form", title: "Release approval", fields: ["env", "approved", "retries"] },
      setProd: { kind: "set_state", stateKey: "env", value: "production" },
      reset: { kind: "reset_state" },
      copy: { kind: "copy_text", textTemplate: "ENV={{env}} RETRIES={{retries}}" },
      open: { kind: "open_file", relativePath: "crates/goat2-contracts/src/genui.rs", line: 12 },
      propose: { kind: "run_command_proposal", commandTemplate: "pnpm --filter @goat2/client test", rationale: "Run unit tests" },
      dismiss: { kind: "dismiss" },
    },
    root: {
      type: "stack",
      id: "root",
      direction: "vertical",
      gap: "default",
      children: [
        { type: "heading", id: "h-1", text: "Checks", level: 2 },
        { type: "text", id: "txt-summary", text: "Placeholder", style: "body", tone: "neutral" },
        { type: "badge", id: "b-1", label: "Zero egress", tone: "info" },
        {
          type: "grid",
          id: "g-1",
          columns: 2,
          gap: "compact",
          children: [
            { type: "metric", id: "m-1", label: "Nodes", value: "22", delta: "+22", unit: "types" },
            { type: "progress", id: "p-1", value: 80, max: 100, label: "Readiness" },
          ],
        },
        { type: "divider", id: "d-1", label: "Details" },
        { type: "spacer", id: "s-1", size: "compact" },
        {
          type: "section",
          id: "sec-1",
          title: "Inspection",
          collapsible: true,
          defaultCollapsed: false,
          children: [
            { type: "key_value", id: "kv-1", items: [{ key: "Protocol", value: "v1", mono: true }] },
            {
              type: "table",
              id: "t-1",
              caption: "Gate results",
              columns: [
                { key: "gate", label: "Gate", align: "start" },
                { key: "ms", label: "ms", align: "end", numeric: true },
              ],
              rows: [["contracts", "42"]],
            },
            { type: "code", id: "c-1", language: "bash", code: "cargo test -p goat2-contracts", copyable: true },
            { type: "callout", id: "cal-note", title: "CSP Safe", body: "No iframe or remote requests.", tone: "neutral" },
            { type: "list", id: "l-1", style: "checklist", items: [{ text: "Bindings verified", checked: true }] },
          ],
        },
        {
          type: "tabs",
          id: "tabs-1",
          stateKey: "activeTab",
          tabs: [
            {
              id: "controls",
              label: "Controls",
              children: [
                { type: "text_input", id: "inp-notes", label: "Notes", stateKey: "notes", placeholder: "Add notes", submitIntentId: "send" },
                {
                  type: "select",
                  id: "sel-env",
                  label: "Environment",
                  stateKey: "env",
                  options: [
                    { value: "staging", label: "Staging" },
                    { value: "production", label: "Production" },
                  ],
                },
                { type: "toggle", id: "tog-app", label: "Approved", stateKey: "approved", description: "Allow dispatch" },
                { type: "slider", id: "sld-ret", label: "Retries", stateKey: "retries", min: 0, max: 5, step: 1, unit: "x" },
                {
                  type: "radio_group",
                  id: "rad-env",
                  label: "Track",
                  stateKey: "env",
                  options: [{ value: "staging", label: "Staging", description: "Default" }],
                },
                { type: "button", id: "btn-send", label: "Send", intentId: "send", variant: "primary" },
              ],
            },
          ],
        },
      ],
    },
  };
}

describe("GenUI Interactive Card Protocol (@goat2/client)", () => {
  it("caps card source by UTF-8 bytes rather than UTF-16 code units", () => {
    const raw = JSON.stringify({
      version: 1,
      cardId: "utf8-cap",
      title: "가".repeat(22_000),
      root: { type: "divider", id: "divider" },
    });
    expect(raw.length).toBeLessThan(65_536);
    expect(new TextEncoder().encode(raw).byteLength).toBeGreaterThan(65_536);
    expect(parseGenUiCard(raw)).toMatchObject({ ok: false, code: "payload_too_large" });
  });

  it("parses all 22 node types, 5 state bindings, and 8 typed intents", () => {
    const raw = JSON.stringify(buildFullCard());
    const parsed = parseGenUiCard(raw);
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) return;
    expect(parsed.spec.bindings).toHaveLength(5);
    expect(Object.keys(parsed.spec.intents ?? {})).toHaveLength(8);
  });

  it("evaluates all 5 bindings and resolves all 8 typed intents deterministically", () => {
    const parsed = parseGenUiCard(JSON.stringify(buildFullCard()));
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) return;

    let state = createGenUiCardState(parsed.spec);
    let evaluated = evaluateGenUiBindings(parsed.spec, state);
    expect(evaluated.values["total"]).toBe(2);
    expect(evaluated.hiddenNodeIds.has("cal-note")).toBe(false);
    expect(evaluated.disabledNodeIds.has("btn-send")).toBe(false);
    expect(evaluated.textOverrides.get("txt-summary")).toBe("Env staging (retries=2, total=2)");

    state = reduceGenUiCardState(parsed.spec, state, { type: "set", key: "approved", value: false });
    evaluated = evaluateGenUiBindings(parsed.spec, state);
    expect(evaluated.hiddenNodeIds.has("cal-note")).toBe(true);
    expect(evaluated.disabledNodeIds.has("btn-send")).toBe(true);

    expect(resolveGenUiIntent("send", parsed.spec, state)).toEqual({
      kind: "send_prompt",
      text: "Deploy to staging with 2 retries: Ready for canary",
    });
    expect(resolveGenUiIntent("submit", parsed.spec, state)).toMatchObject({
      kind: "submit_form",
      title: "Release approval",
      payload: { env: "staging", approved: false, retries: 2 },
    });
    expect(resolveGenUiIntent("setProd", parsed.spec, state)).toEqual({
      kind: "set_state",
      stateKey: "env",
      value: "production",
    });
    expect(resolveGenUiIntent("reset", parsed.spec, state)).toEqual({ kind: "reset_state" });
    expect(resolveGenUiIntent("copy", parsed.spec, state)).toEqual({
      kind: "copy_text",
      text: "ENV=staging RETRIES=2",
    });
    expect(resolveGenUiIntent("open", parsed.spec, state)).toEqual({
      kind: "open_file",
      relativePath: "crates/goat2-contracts/src/genui.rs",
      line: 12,
    });
    expect(resolveGenUiIntent("propose", parsed.spec, state)).toEqual({
      kind: "run_command_proposal",
      command: "pnpm --filter @goat2/client test",
      rationale: "Run unit tests",
    });
    expect(resolveGenUiIntent("dismiss", parsed.spec, state)).toEqual({ kind: "dismiss" });
  });

  it("blocks zero-egress violations, script/CSS injection, path traversal, and prototype pollution", () => {
    const base = buildFullCard();

    const httpsUrl = parseGenUiCard(JSON.stringify({ ...base, title: "Load https://evil.example/a.png" }));
    expect(httpsUrl.ok).toBe(false);

    const scriptTag = parseGenUiCard(JSON.stringify({ ...base, subtitle: "<script>alert(1)</script>" }));
    expect(scriptTag.ok).toBe(false);

    const cssUrl = parseGenUiCard(JSON.stringify({ ...base, subtitle: "background: url(x)" }));
    expect(cssUrl.ok).toBe(false);

    const traversal = parseGenUiCard(
      JSON.stringify({
        ...base,
        intents: { ...base.intents, open: { kind: "open_file", relativePath: "../../etc/passwd" } },
      }),
    );
    expect(traversal.ok).toBe(false);

    const absPath = parseGenUiCard(
      JSON.stringify({
        ...base,
        intents: { ...base.intents, open: { kind: "open_file", relativePath: "/etc/passwd" } },
      }),
    );
    expect(absPath.ok).toBe(false);

    for (const relativePath of ["~/Documents/example.txt", "~", "~other/notes.md"]) {
      const home = parseGenUiCard(
        JSON.stringify({ ...base, intents: { ...base.intents, open: { kind: "open_file", relativePath } } }),
      );
      expect(home.ok, relativePath).toBe(false);
    }

    const proto = parseGenUiCard('{"version":1,"cardId":"c1","initialState":{"__proto__":true},"root":{"type":"divider","id":"d1"}}');
    expect(proto.ok).toBe(false);
  });

  it("marks incomplete streaming JSON cleanly without throwing", () => {
    const partial = parseGenUiCard('{"version":1,"cardId":"stream"', { streaming: true });
    expect(partial.ok).toBe(false);
    if (!partial.ok) {
      expect(partial.incomplete).toBe(true);
    }
  });

  it("accepts null optional fields matching Rust serde and JSON schema", () => {
    const withNulls = parseGenUiCard(
      JSON.stringify({
        version: 1,
        cardId: "null_opts",
        title: null,
        subtitle: null,
        dismissible: null,
        initialState: null,
        bindings: null,
        intents: {
          open: { kind: "open_file", relativePath: "src/index.ts", line: null },
        },
        root: {
          type: "stack",
          id: "root",
          direction: null,
          gap: null,
          children: [
            { type: "heading", id: "h1", text: "Hello", level: null },
            { type: "code", id: "c1", code: "echo ok", language: null, copyable: null },
          ],
        },
      }),
    );
    expect(withNulls.ok).toBe(true);
  });

  it("allows // code comments while blocking protocol-relative URLs", () => {
    const withComment = parseGenUiCard(
      JSON.stringify({
        version: 1,
        cardId: "code_comment",
        root: {
          type: "code",
          id: "c1",
          language: "ts",
          code: "// leading comment\nconst n = 42; // trailing comment",
        },
      }),
    );
    expect(withComment.ok).toBe(true);

    const protoRel = parseGenUiCard(
      JSON.stringify({
        version: 1,
        cardId: "proto_rel",
        title: "Load //evil.example/pixel.png",
        root: { type: "divider", id: "d1" },
      }),
    );
    expect(protoRel.ok).toBe(false);
  });
});

describe("zero-egress parity with the Rust validator", () => {
  // Shared with crates/goat2-contracts/src/genui/tests.rs (the Rust validator is the reference).
  async function vectors(): Promise<{
    readonly text: ReadonlyArray<{ readonly text: string; readonly blocked: boolean }>;
    readonly paths: ReadonlyArray<{ readonly path: string; readonly ok: boolean }>;
  }> {
    const fs = (await import("node:fs" as string)) as { readFileSync(path: object, encoding: "utf8"): string };
    const { URL } = globalThis as unknown as { URL: new (input: string, base: string) => object };
    const url = new URL(
      "../../../../crates/goat2-contracts/src/genui/text_vectors.json",
      (import.meta as unknown as { url: string }).url,
    );
    return JSON.parse(fs.readFileSync(url, "utf8"));
  }
  const card = (title: string) =>
    parseGenUiCard(JSON.stringify({ version: 1, cardId: "vector", title, root: { type: "divider", id: "d1" } }));

  it("blocks and allows exactly the shared text vectors", async () => {
    const mismatches: string[] = [];
    for (const vector of (await vectors()).text) {
      const result = card(vector.text);
      const blocked = !result.ok && result.code === "egress_or_script_blocked";
      if (blocked !== vector.blocked || (!vector.blocked && !result.ok)) {
        mismatches.push(`${JSON.stringify(vector.text)} expected ${vector.blocked ? "blocked" : "allowed"}`);
      }
    }
    expect(mismatches).toEqual([]);
  });

  it("accepts and refuses exactly the shared relative path vectors", async () => {
    const mismatches: string[] = [];
    for (const vector of (await vectors()).paths) {
      let ok = true;
      try {
        validateGenUiRelativePath(vector.path);
      } catch {
        ok = false;
      }
      if (ok !== vector.ok) mismatches.push(`${JSON.stringify(vector.path)} expected ${vector.ok ? "ok" : "refused"}`);
    }
    expect(mismatches).toEqual([]);
    // Lengths are UTF-8 bytes, like Rust.
    expect(() => validateGenUiRelativePath("\u00e9".repeat(256))).not.toThrow();
    expect(() => validateGenUiRelativePath("\u00e9".repeat(257))).toThrow();
  });

  it("counts text length in characters, like Rust", () => {
    expect(card("\u{1F642}".repeat(4096)).ok).toBe(true);
    const tooLong = card("\u{1F642}".repeat(4097));
    expect(tooLong.ok ? null : tooLong.code).toBe("string_too_long");
  });
});
