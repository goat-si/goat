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
