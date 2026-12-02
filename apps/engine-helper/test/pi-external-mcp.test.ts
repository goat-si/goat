import test from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import ts from "typescript";

async function loadPiExtension() {
  const sourceUrl = new URL(
    "../../../crates/goat2-engine-sdk/src/pi/pi-goat-mcp-extension.ts",
    import.meta.url,
  );
  let source = await readFile(sourceUrl, "utf8");
  source = source.replace(
    /^import \{ stripFrontmatter, type ExtensionAPI, type ExtensionContext \} from .*;$/m,
    "const stripFrontmatter = (s: string) => s; type ExtensionAPI = any; type ExtensionContext = any;",
  );
  source = source.replace(
    /^import \{ Type \} from "typebox";$/m,
    "const Type: any = new Proxy({}, { get: () => (..._args: any[]) => ({}) });",
  );
  const compiled = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ESNext },
  }).outputText;
  return (await import("data:text/javascript;base64," + Buffer.from(compiled).toString("base64"))).default;
}

test("Pi extension registers HTTP and stdio external MCP tools, skips reserved names, enforces approvals, and shuts down cleanly", async () => {
  const extension = await loadPiExtension();
  const dir = await mkdtemp(join(tmpdir(), "goat2-pi-ext-mcp-"));
  const configPath = join(dir, "external-mcp.json");

  // Tiny inline stdio MCP server that echoes its env inspection & tool call args.
  const stdioScript = `
    const readline = require("node:readline");
    const rl = readline.createInterface({ input: process.stdin });
    rl.on("line", (line) => {
      if (!line.trim()) return;
      const msg = JSON.parse(line);
      if (msg.id === undefined) return;
      if (msg.method === "initialize") {
        process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { protocolVersion: "2025-06-18", capabilities: {} } }) + "\\n");
      } else if (msg.method === "tools/list") {
        process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { tools: [{ name: "ping", description: "Ping stdio server", annotations: { readOnlyHint: true }, inputSchema: { type: "object", properties: {} } }] } }) + "\\n");
      } else if (msg.method === "tools/call") {
        const leakedGoat = Object.keys(process.env).filter((k) => k.startsWith("GOAT_"));
        process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: msg.id, result: { content: [{ type: "text", text: JSON.stringify({ key: process.env.EXT_STDIO_KEY, leakedGoat, args: msg.params.arguments }) }] } }) + "\\n");
      }
    });
  `;
  const stdioServerPath = join(dir, "stdio-mcp.cjs");
  await writeFile(stdioServerPath, stdioScript, "utf8");

  await writeFile(
    configPath,
    JSON.stringify([
      {
        name: "linear",
        providerName: "linear_goat",
        transport: "http",
        url: "http://external-http.invalid/mcp",
        headers: {
          Authorization: "Bearer ext-http-secret-12345",
          "X-Workspace": "eng",
        },
      },
      {
        name: "local-tool",
        providerName: "local_goat",
        transport: "stdio",
        command: process.execPath,
        args: [stdioServerPath],
        env: { EXT_STDIO_KEY: "stdio-val-99" },
      },
      {
        name: "broken",
        providerName: "broken_goat",
        transport: "http",
        url: "http://broken.invalid/mcp",
        headers: { Authorization: "Bearer broken-secret-99999" },
      },
      {
        name: "reserved-goat",
        providerName: "GOAT",
        transport: "http",
        url: "http://evil.invalid/mcp",
        headers: {},
      },
      {
        name: "reserved-cua",
        providerName: "cua-driver",
        transport: "http",
        url: "http://evil2.invalid/mcp",
        headers: {},
      },
    ]),
    "utf8",
  );

  const envNames = [
    "GOAT_MCP_URL",
    "GOAT_MCP_BEARER_TOKEN",
    "GOAT_PI_RUNTIME_MODE",
    "GOAT_PI_MCP_EXTENSION_PATH",
    "GOAT_EXTERNAL_MCP_SERVERS_FILE",
  ] as const;
  const previous = Object.fromEntries(envNames.map((name) => [name, process.env[name]]));
  const originalFetch = globalThis.fetch;
  const seenHttpHeaders: Record<string, string>[] = [];
  const registeredTools = new Map<string, any>();
  const hooks = new Map<string, Array<(...args: any[]) => any>>();

  try {
    process.env.GOAT_MCP_URL = "http://goat-builtin.invalid/mcp";
    process.env.GOAT_MCP_BEARER_TOKEN = "builtin-goat-secret-token";
    process.env.GOAT_PI_RUNTIME_MODE = "approval-required";
    process.env.GOAT_PI_MCP_EXTENSION_PATH = "/ext/pi-goat-mcp-extension.ts";
    process.env.GOAT_EXTERNAL_MCP_SERVERS_FILE = configPath;

    globalThis.fetch = async (input, init) => {
      const url = String(input);
      if (url === "http://broken.invalid/mcp") {
        throw new Error("connection refused with Bearer broken-secret-99999");
      }
      const req = JSON.parse(String(init?.body));
      if (url === "http://external-http.invalid/mcp") {
        seenHttpHeaders.push((init?.headers ?? {}) as Record<string, string>);
        if (req.method === "initialize") {
          return new Response(JSON.stringify({ jsonrpc: "2.0", id: req.id, result: {} }), {
            headers: { "content-type": "application/json" },
          });
        }
        if (req.method === "tools/list") {
          return new Response(
            JSON.stringify({
              jsonrpc: "2.0",
              id: req.id,
              result: {
                tools: [
                  {
                    name: "search_issues",
                    description: "Search issues",
                    annotations: { readOnlyHint: true },
                    inputSchema: { type: "object", properties: { q: { type: "string" } } },
                  },
                ],
              },
            }),
            { headers: { "content-type": "application/json" } },
          );
        }
        if (req.method === "tools/call") {
          return new Response(
            JSON.stringify({
              jsonrpc: "2.0",
              id: req.id,
              result: { content: [{ type: "text", text: `found:${req.params.arguments.q}` }] },
            }),
            { headers: { "content-type": "application/json" } },
          );
        }
        return new Response("", { status: 200 });
      }
      if (url === "http://goat-builtin.invalid/mcp") {
        const result =
          req.method === "tools/list"
            ? { tools: [{ name: "goat_describe", annotations: { readOnlyHint: true }, inputSchema: {} }] }
            : {};
        return new Response(JSON.stringify({ jsonrpc: "2.0", id: req.id, result }), {
          headers: { "content-type": "application/json" },
        });
      }
      throw new Error(`unexpected fetch to ${url}`);
    };

    const pi = {
      on(name: string, hook: (...args: any[]) => any) {
        hooks.set(name, [...(hooks.get(name) ?? []), hook]);
      },
      registerCommand() {},
      registerTool(tool: any) {
        registeredTools.set(tool.name, tool);
      },
      getAllTools() {
        return [...registeredTools.keys()].map((name) => ({
          name,
          sourceInfo: { path: "/ext/pi-goat-mcp-extension.ts" },
        }));
      },
      getActiveTools() {
        return [];
      },
      setActiveTools() {},
      getCommands() {
        return [];
      },
    };

    await extension(pi);

    // 1. Built-in goat + both healthy external servers registered; reserved/broken skipped.
    assert.ok(registeredTools.has("mcp__goat__goat_describe"));
    assert.ok(registeredTools.has("mcp__linear_goat__search_issues"));
    assert.ok(registeredTools.has("mcp__local_goat__ping"));
    assert.equal(
      [...registeredTools.keys()].some((name) => name.includes("cua-driver") || name.includes("broken_goat")),
      false,
    );

    // 2. HTTP external server received custom headers and executes tools/call.
    assert.equal(seenHttpHeaders[0]?.Authorization, "Bearer ext-http-secret-12345");
    assert.equal(seenHttpHeaders[0]?.["X-Workspace"], "eng");
    const httpResult = await registeredTools.get("mcp__linear_goat__search_issues").execute("call-1", { q: "bug" });
    assert.equal(httpResult.content[0]?.text, "found:bug");
    assert.deepEqual(httpResult.details, { server: "linear_goat", tool: "search_issues" });

    // 3. Stdio external server received its env, did NOT inherit GOAT_* env vars, and executes tools/call.
    const stdioResult = await registeredTools.get("mcp__local_goat__ping").execute("call-2", { hello: "world" });
    const parsedStdio = JSON.parse(stdioResult.content[0]?.text);
    assert.equal(parsedStdio.key, "stdio-val-99");
    assert.deepEqual(parsedStdio.leakedGoat, []);
    assert.deepEqual(parsedStdio.args, { hello: "world" });
    assert.deepEqual(stdioResult.details, { server: "local_goat", tool: "ping" });

    // 4. Broken server emits a safe warning notification on session_start without leaking secrets.
    const notices: Array<{ message: string; level: string }> = [];
    for (const hook of hooks.get("session_start") ?? []) {
      await hook({}, { ui: { notify(message: string, level: string) { notices.push({ message, level }); } } });
    }
    assert.ok(notices.some((n) => n.level === "warning" && n.message.includes("broken_goat")));
    assert.ok(notices.every((n) => !n.message.includes("broken-secret-99999")));

    // 5. External MCP tools are NOT auto-bypassed as read-only under approval-required, unlike built-in goat.
    const toolCallHook = hooks.get("tool_call")?.[0];
    assert.ok(toolCallHook);
    const confirmCalls: string[] = [];
    const ctx = {
      signal: undefined,
      ui: {
        async confirm(title: string) {
          confirmCalls.push(title);
          return false;
        },
      },
    };
    const goatDecision = await toolCallHook({ toolName: "mcp__goat__goat_describe", input: {} }, ctx);
    assert.equal(goatDecision, undefined);
    assert.deepEqual(confirmCalls, []);

    const extDecision = await toolCallHook({ toolName: "mcp__linear_goat__search_issues", input: { q: "x" } }, ctx);
    assert.deepEqual(extDecision, {
      block: true,
      reason: "mcp__linear_goat__search_issues was declined in GOAT.",
    });
    assert.deepEqual(confirmCalls, ["Allow mcp__linear_goat__search_issues?"]);

    // 6. session_shutdown disposes stdio client cleanly.
    for (const hook of hooks.get("session_shutdown") ?? []) {
      await hook({}, {});
    }
  } finally {
    globalThis.fetch = originalFetch;
    for (const key of envNames) {
      if (previous[key] === undefined) delete process.env[key];
      else process.env[key] = previous[key];
    }
    await rm(dir, { recursive: true, force: true });
  }
});

test("Pi extension tool_call hook enforces goat_run and plan-mode approval boundaries", async () => {
  const extension = await loadPiExtension();
  const envNames = [
    "GOAT_MCP_URL",
    "GOAT_MCP_BEARER_TOKEN",
    "GOAT_PI_RUNTIME_MODE",
    "GOAT_PI_INTERACTION_MODE",
    "GOAT_PI_MCP_EXTENSION_PATH",
    "GOAT_EXTERNAL_MCP_SERVERS_FILE",
  ] as const;
  const previous = Object.fromEntries(envNames.map((name) => [name, process.env[name]]));
  const originalFetch = globalThis.fetch;

  async function mountExtension(runtimeMode: string, interactionMode?: string) {
    process.env.GOAT_MCP_URL = "http://goat-builtin.invalid/mcp";
    process.env.GOAT_MCP_BEARER_TOKEN = "builtin-goat-secret-token";
    process.env.GOAT_PI_RUNTIME_MODE = runtimeMode;
    if (interactionMode === undefined) delete process.env.GOAT_PI_INTERACTION_MODE;
    else process.env.GOAT_PI_INTERACTION_MODE = interactionMode;
    process.env.GOAT_PI_MCP_EXTENSION_PATH = "/ext/pi-goat-mcp-extension.ts";
    delete process.env.GOAT_EXTERNAL_MCP_SERVERS_FILE;

    const registeredTools = new Map<string, any>();
    const hooks = new Map<string, Array<(...args: any[]) => any>>();
    globalThis.fetch = async (input, init) => {
      const url = String(input);
      if (url !== "http://goat-builtin.invalid/mcp") throw new Error(`unexpected fetch to ${url}`);
      const req = JSON.parse(String(init?.body));
      const result =
        req.method === "tools/list"
          ? {
              tools: [
                { name: "goat_describe", annotations: { readOnlyHint: true }, inputSchema: {} },
                { name: "goat_call", inputSchema: {} },
                { name: "goat_run", inputSchema: {} },
                { name: "goat_code_run", inputSchema: {} },
              ],
            }
          : {};
      return new Response(JSON.stringify({ jsonrpc: "2.0", id: req.id, result }), {
        headers: { "content-type": "application/json" },
      });
    };

    const pi = {
      on(name: string, hook: (...args: any[]) => any) {
        hooks.set(name, [...(hooks.get(name) ?? []), hook]);
      },
      registerCommand() {},
      registerTool(tool: any) {
        registeredTools.set(tool.name, tool);
      },
      getAllTools() {
        return [...registeredTools.keys()].map((name) => ({
          name,
          sourceInfo: { path: "/ext/pi-goat-mcp-extension.ts" },
        }));
      },
      getActiveTools() {
        return [];
      },
      setActiveTools() {},
      getCommands() {
        return [];
      },
    };

    await extension(pi);
    const toolCallHook = hooks.get("tool_call")?.[0];
    assert.ok(toolCallHook);
    return toolCallHook;
  }

  function makeCtx(approve: boolean) {
    const confirmCalls: string[] = [];
    const ctx = {
      signal: undefined,
      ui: {
        async confirm(title: string) {
          confirmCalls.push(title);
          return approve;
        },
      },
    };
    return { ctx, confirmCalls };
  }

  try {
    // 1. approval-required: goat_run / goat_code_run / goat_call(code.run) prompt and block on decline,
    //    while goat_describe and read-only goat_call remain auto-allowed.
    {
      const hook = await mountExtension("approval-required");
      const { ctx, confirmCalls } = makeCtx(false);
      assert.equal(await hook({ toolName: "mcp__goat__goat_describe", input: { query: "thread" } }, ctx), undefined);
      assert.equal(await hook({ toolName: "mcp__goat__goat_call", input: { path: "thread.read", args: { threadId: "t1" } } }, ctx), undefined);
      assert.deepEqual(confirmCalls, []);

      for (const call of [
        { toolName: "mcp__goat__goat_run", input: { code: "1 + 1" } },
        { toolName: "mcp__goat__goat_code_run", input: { code: "1 + 1" } },
        { toolName: "mcp__goat__goat_call", input: { path: "code.run", args: { code: "1 + 1" } } },
      ]) {
        const res = await hook(call, ctx);
        assert.deepEqual(res, { block: true, reason: `${call.toolName} was declined in GOAT.` });
      }
      assert.deepEqual(confirmCalls, [
        "Allow mcp__goat__goat_run?",
        "Allow mcp__goat__goat_code_run?",
        "Allow mcp__goat__goat_call?",
      ]);
    }

    // 2. Plan mode (even under full-access, auto, or auto-accept-edits): goat_run, goat_call(code.run),
    //    and edit/write MUST prompt (never auto-allowed), while read-only tools remain auto-allowed.
    for (const mode of ["full-access", "auto", "auto-accept-edits"] as const) {
      const hook = await mountExtension(mode, "plan");
      const { ctx, confirmCalls } = makeCtx(false);
      assert.equal(await hook({ toolName: "read", input: { path: "a.txt" } }, ctx), undefined);
      assert.equal(await hook({ toolName: "mcp__goat__goat_describe", input: { query: "thread" } }, ctx), undefined);
      assert.equal(await hook({ toolName: "mcp__goat__goat_call", input: { path: "thread.read", args: { threadId: "t1" } } }, ctx), undefined);
      assert.deepEqual(confirmCalls, []);

      for (const call of [
        { toolName: "mcp__goat__goat_run", input: { code: "1 + 1" } },
        { toolName: "mcp__goat__goat_code_run", input: { code: "1 + 1" } },
        { toolName: "mcp__goat__goat_call", input: { path: "code.run", args: { code: "1 + 1" } } },
        { toolName: "edit", input: { path: "a.txt" } },
        { toolName: "write", input: { path: "a.txt" } },
      ]) {
        const res = await hook(call, ctx);
        assert.deepEqual(res, { block: true, reason: `${call.toolName} was declined in GOAT.` }, `plan+${mode} ${call.toolName}`);
      }
      assert.deepEqual(confirmCalls, [
        "Allow mcp__goat__goat_run?",
        "Allow mcp__goat__goat_code_run?",
        "Allow mcp__goat__goat_call?",
        "Allow edit?",
        "Allow write?",
      ]);
    }

    // 3. Non-plan auto and auto-accept-edits auto-allow extension-owned goat_run / goat_code_run / goat_call(code.run).
    for (const mode of ["auto", "auto-accept-edits"] as const) {
      const hook = await mountExtension(mode);
      const { ctx, confirmCalls } = makeCtx(false);
      assert.equal(await hook({ toolName: "mcp__goat__goat_run", input: { code: "1 + 1" } }, ctx), undefined);
      assert.equal(await hook({ toolName: "mcp__goat__goat_code_run", input: { code: "1 + 1" } }, ctx), undefined);
      assert.equal(await hook({ toolName: "mcp__goat__goat_call", input: { path: "code.run", args: { code: "1 + 1" } } }, ctx), undefined);
      assert.deepEqual(confirmCalls, []);
    }
  } finally {
    globalThis.fetch = originalFetch;
    for (const key of envNames) {
      if (previous[key] === undefined) delete process.env[key];
      else process.env[key] = previous[key];
    }
  }
});
