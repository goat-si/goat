// @ts-check
import rule from "../src/rules/no-unregistered-mcp-tool.js";
import { code, ruleTester } from "./helpers.js";

const bridge = "crates/goat2-engine-sdk/src/pi/bridge.ts";
const handWritten = (/** @type {string} */ name) => ({ messageId: "handWrittenTool", data: { name } });

ruleTester().run("no-unregistered-mcp-tool", rule, {
  valid: [
    {
      name: "forwarding what the GOAT MCP server lists",
      filename: bridge,
      code: code(
        "for (const tool of await client.listTools(signal)) {",
        "  pi.registerTool({",
        "    name: \"mcp__goat__\" + tool.name,",
        "    label: tool.name,",
        "    parameters: jsonSchemaToTypebox(tool.inputSchema),",
        "    async execute(id, params) { return client.callTool(tool.name, params); },",
        "  });",
        "}",
      ),
    },
    { filename: bridge, code: "const result = await client.callTool(\"thread.read\", { threadId });" },
    { filename: bridge, code: "server.setRequestHandler(InitializeRequestSchema, async () => ({}));" },
    { filename: bridge, code: "const Entry = Schema.Struct({ name: Schema.String, inputSchema: Schema.Unknown });" },
    { filename: bridge, code: "const pick = { name: \"thread.read\", effect: \"read\" };" },
    { name: "tool() on something that is not an MCP server", filename: bridge, code: "program.tool(\"lint\", options);" },
    {
      name: "a forwarded registration with the listed schema",
      filename: bridge,
      code: "server.registerTool(tool.name, { description: tool.description, inputSchema: tool.inputSchema }, handler);",
    },
    { name: "the catalog itself", filename: "crates/goat2-host-mcp-catalog/src/registry.ts", code: "registerTool({ name: \"thread.read\", inputSchema: {} });" },
    { name: "the catalog with a Windows path", filename: "crates\\goat2-host-mcp-catalog\\codegen\\emit.ts", code: "registerTool({ name: \"thread.read\", inputSchema: {} });" },
    { filename: "scripts/lib/mcp-catalog-codegen.ts", code: "const entry = { name: \"thread.read\", inputSchema: { type: \"object\" } };" },
    { filename: "crates/goat2-engine-sdk/src/pi/bridge.test.ts", code: "pi.registerTool({ name: \"goat_fake\", parameters: Type.Object({}) });" },
  ],
  invalid: [
    {
      filename: bridge,
      code: "pi.registerTool({ name: \"goat_custom\", parameters: Type.Object({}), async execute() { return {}; } });",
      errors: [handWritten("goat_custom")],
    },
    {
      filename: bridge,
      code: "server.registerTool(\"goat_custom\", { inputSchema: {} }, handler);",
      errors: [handWritten("goat_custom")],
    },
    {
      filename: bridge,
      code: "server.tool(\"goat_custom\", { query: z.string() }, handler);",
      errors: [handWritten("goat_custom")],
    },
    {
      filename: bridge,
      code: "pi.registerTool({ name: prefix + name, parameters: Type.Object({ query: Type.String() }) });",
      errors: [{ messageId: "inlineSchema", data: { method: "registerTool" } }],
    },
    {
      filename: bridge,
      code: "server.setRequestHandler(ListToolsRequestSchema, async () => ({ tools }));",
      errors: [{ messageId: "toolsHandler", data: { schema: "ListToolsRequestSchema" } }],
    },
    {
      name: "a computed name with a hand-written JSON schema",
      filename: bridge,
      code: "server.registerTool(name, { type: \"object\", properties: { query: { type: \"string\" } } });",
      errors: [{ messageId: "inlineSchema", data: { method: "registerTool" } }],
    },
    {
      filename: bridge,
      code: "this.mcpServer.tool(name, { query: z.string() }, handler);",
      errors: [{ messageId: "inlineSchema", data: { method: "tool" } }],
    },
    {
      filename: bridge,
      code: "server.setRequestHandler(types.CallToolRequestSchema, handleCall);",
      errors: [{ messageId: "toolsHandler", data: { schema: "CallToolRequestSchema" } }],
    },
    {
      filename: "apps/desktop/src/mcp/extraTools.ts",
      code: "export const tools = [{ name: \"goat_extra\", description: \"x\", inputSchema: { type: \"object\" } }];",
      errors: [handWritten("goat_extra")],
    },
    {
      name: "a Windows path outside the catalog",
      filename: "crates\\goat2-engine-sdk\\src\\pi\\bridge.ts",
      code: "pi.registerTool({ name: \"goat_custom\", parameters: {} });",
      errors: [handWritten("goat_custom")],
    },
  ],
});
