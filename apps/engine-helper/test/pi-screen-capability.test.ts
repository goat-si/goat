import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import ts from "typescript";

// Exercise the embedded extension's real prompt hook with a synthetic MCP catalog. The two
// Pi-only imports are replaced because the actual Pi runtime is not a workspace dependency.
test("Pi only receives screen guidance when its MCP catalog advertises screen cells", async () => {
  const sourceUrl = new URL("../../../crates/goat2-engine-sdk/src/pi/pi-goat-mcp-extension.ts", import.meta.url);
  let source = await readFile(sourceUrl, "utf8");
  source = source.replace(/^import \{ stripFrontmatter, type ExtensionAPI, type ExtensionContext \} from .*;$/m, "const stripFrontmatter = (s: string) => s; type ExtensionAPI = any; type ExtensionContext = any;");
  source = source.replace(/^import \{ Type \} from "typebox";$/m, "const Type: any = new Proxy({}, { get: () => (..._args: any[]) => ({}) });");
  const compiled = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ESNext } }).outputText;
  const extension = (await import("data:text/javascript;base64," + Buffer.from(compiled).toString("base64"))).default;
  const names = ["GOAT_MCP_URL", "GOAT_MCP_BEARER_TOKEN", "GOAT_SCREEN_CODE_SKILL", "GOAT_BROWSER_TOOLS", "GOAT_SCREEN_CODE_SKILL_GATE"] as const;
  const previous = Object.fromEntries(names.map((name) => [name, process.env[name]]));
  const originalFetch = globalThis.fetch;
  try {
    process.env.GOAT_MCP_URL = "http://example.invalid/mcp";
    process.env.GOAT_MCP_BEARER_TOKEN = "test-token";
    process.env.GOAT_SCREEN_CODE_SKILL = "on";
    process.env.GOAT_BROWSER_TOOLS = "on";
    delete process.env.GOAT_SCREEN_CODE_SKILL_GATE;
    for (const offered of [false, true]) {
      globalThis.fetch = async (_url, init) => {
        const request = JSON.parse(String(init?.body));
        const result = request.method === "tools/list" ? { tools: offered ? [{ name: "goat_screen_run", inputSchema: {} }] : [] } : {};
        return new Response(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }), { headers: { "content-type": "application/json" } });
      };
      const hooks = new Map<string, Array<(...args: any[]) => any>>();
      const pi = {
        on(name: string, hook: (...args: any[]) => any) { hooks.set(name, [...(hooks.get(name) ?? []), hook]); },
        registerCommand() {}, registerTool() {}, getAllTools() { return []; },
        getActiveTools() { return []; }, setActiveTools() {}, getCommands() { return []; },
      };
      await extension(pi);
      const start = hooks.get("before_agent_start")?.at(-1);
      assert.ok(start);
      const output = await start({ systemPrompt: "base" }, { model: undefined });
      assert.equal(output.systemPrompt.includes("goat_screen_run"), offered);
    }
  } finally {
    globalThis.fetch = originalFetch;
    for (const key of names) {
      if (previous[key] === undefined) delete process.env[key]; else process.env[key] = previous[key];
    }
  }
});

test("Pi tool_call scrubs goat_screen_run and goat_call(screen.run) confirms", async () => {
  const sourceUrl = new URL("../../../crates/goat2-engine-sdk/src/pi/pi-goat-mcp-extension.ts", import.meta.url);
  let source = await readFile(sourceUrl, "utf8");
  source = source.replace(/^import \{ stripFrontmatter, type ExtensionAPI, type ExtensionContext \} from .*;$/m, "const stripFrontmatter = (s: string) => s; type ExtensionAPI = any; type ExtensionContext = any;");
  source = source.replace(/^import \{ Type \} from "typebox";$/m, "const Type: any = new Proxy({}, { get: () => (..._args: any[]) => ({}) });");
  const compiled = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ESNext } }).outputText;
  const extension = (await import("data:text/javascript;base64," + Buffer.from(compiled).toString("base64"))).default;
  const names = ["GOAT_MCP_URL", "GOAT_MCP_BEARER_TOKEN", "GOAT_PI_RUNTIME_MODE", "GOAT_PI_MCP_EXTENSION_PATH"] as const;
  const previous = Object.fromEntries(names.map((name) => [name, process.env[name]]));
  const originalFetch = globalThis.fetch;
  try {
    process.env.GOAT_MCP_URL = "http://example.invalid/mcp";
    process.env.GOAT_MCP_BEARER_TOKEN = "test-token";
    process.env.GOAT_PI_RUNTIME_MODE = "approval-required";
    process.env.GOAT_PI_MCP_EXTENSION_PATH = "/virtual/pi-goat-mcp-extension.ts";
    globalThis.fetch = async (_url, init) => {
      const request = JSON.parse(String(init?.body));
      const result = request.method === "tools/list"
        ? { tools: [{ name: "goat_screen_run", inputSchema: {} }, { name: "goat_call", inputSchema: {} }] }
        : {};
      return new Response(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }), { headers: { "content-type": "application/json" } });
    };
    const hooks = new Map<string, Array<(...args: any[]) => any>>();
    const registered: Array<{ name: string; sourceInfo: { path: string } }> = [];
    const pi = {
      on(name: string, hook: (...args: any[]) => any) { hooks.set(name, [...(hooks.get(name) ?? []), hook]); },
      registerCommand() {},
      registerTool(tool: { name: string }) { registered.push({ name: tool.name, sourceInfo: { path: "/virtual/pi-goat-mcp-extension.ts" } }); },
      getAllTools() { return registered; },
      getActiveTools() { return []; }, setActiveTools() {}, getCommands() { return []; },
    };
    await extension(pi);
    const toolCall = hooks.get("tool_call")?.at(-1);
    assert.ok(toolCall);

    const confirms: Array<[string, string]> = [];
    const ctx = {
      signal: undefined,
      ui: {
        async confirm(title: string, message: string) {
          confirms.push([title, message]);
          return false;
        },
      },
    };

    const direct = await toolCall(
      { toolName: "mcp__goat__goat_screen_run", input: { code: "SOURCE_CANARY", invocationToken: "TOKEN_CANARY" } },
      ctx,
    );
    assert.equal(direct?.block, true);
    const viaCall = await toolCall(
      { toolName: "mcp__goat__goat_call", input: { path: "screen.run", args: { code: "SOURCE_CANARY_2", invocationToken: "TOKEN_CANARY_2" } } },
      ctx,
    );
    assert.equal(viaCall?.block, true);
    const bash = await toolCall({ toolName: "bash", input: { command: "echo hi" } }, ctx);
    assert.equal(bash?.block, true);

    assert.deepEqual(confirms[0], ["Allow Screen tool?", "Tool: goat.goat_screen_run"]);
    assert.deepEqual(confirms[1], ["Allow Screen tool?", "Tool: goat.goat_call (screen.run)"]);
    assert.equal(confirms[2]?.[0], "Allow bash?");
    assert.match(confirms[2]?.[1] ?? "", /echo hi/);
    const serialized = JSON.stringify(confirms);
    assert.ok(!serialized.includes("SOURCE_CANARY"));
    assert.ok(!serialized.includes("TOKEN_CANARY"));
  } finally {
    globalThis.fetch = originalFetch;
    for (const key of names) {
      if (previous[key] === undefined) delete process.env[key]; else process.env[key] = previous[key];
    }
  }
});
