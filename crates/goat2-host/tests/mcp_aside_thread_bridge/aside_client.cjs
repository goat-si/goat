// Runs the MCP client of the Aside installed on this Mac, without starting Aside or touching its settings.
//
// Aside's daemon is one program with its JavaScript inside. This takes the client part out of it (JSON-RPC, HTTP
// transport, client, manager and the agent's tool wrapper) and gives it plain stand-ins for the rest. Nothing of
// Aside is kept in this repository. Prints what each step answered as JSON.
"use strict";
const fs = require("fs");
const path = require("path");
const vm = require("vm");

const VERSIONS = "/Applications/Aside.app/Contents/Frameworks/Aside Framework.framework/Versions";
const DAEMON = "Libraries/AsideDaemon/mac-arm64/Aside Daemon.app/Contents/MacOS/aside-daemon";

function daemon() {
  const found = fs
    .readdirSync(VERSIONS)
    .map((name) => path.join(VERSIONS, name, DAEMON))
    .filter((file) => fs.existsSync(file))
    .sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs);
  if (!found.length) throw new Error("no Aside daemon is installed");
  return fs.readFileSync(found[0]);
}

function compiles(code) {
  try {
    new vm.Script(code);
    return true;
  } catch {
    return false;
  }
}

// From start to the end of the module initialiser that has the text last.
function cut(program, start, last) {
  const from = program.indexOf(start);
  let to = program.indexOf(last, from);
  if (from < 0 || to < 0) throw new Error("this Aside has another client: " + start);
  for (;;) {
    to = program.indexOf("}));", to) + 4;
    const code = program.subarray(from, to).toString("latin1");
    if (compiles(code)) return code;
    if (to - from > 200000) throw new Error("no end of " + start);
  }
}

function client() {
  const program = daemon();
  const code = [
    cut(program, "function normalizeOwnRequestId", "init_client$3=__esmMin"),
    cut(program, "function workspaceMcpServers", "init_manager$1=__esmMin"),
  ].join("\n");
  const made = new Set([...code.matchAll(/\b(init_[\w$]+)=__esmMin/g)].map((m) => m[1]));
  const used = new Set([...code.matchAll(/\b(init_[\w$]+)\(\)/g)].map((m) => m[1]));
  const missing = [...used].filter((name) => !made.has(name));
  const stand_ins =
    "const __esmMin=(f,p)=>()=>(f&&(p=f(f=0)),p);" +
    "const {createHash}=require('crypto'),{existsSync}=require('fs'),{homedir}=require('os');" +
    "const isString$1=x=>typeof x==='string',isObject$12=x=>typeof x==='object'&&x!==null&&!Array.isArray(x);" +
    "const isDataObject=x=>typeof x==='object'&&x!==null,defineTool=x=>x,toLlmContent=r=>r.content;" +
    "const DAEMON_VERSION='test',isCloudRuntime=()=>false,normalizeMcpToolSchema=x=>structuredClone(x);" +
    "const secureMcpFetch=(u,i)=>fetch(u,{...i,redirect:'manual'});" +
    "const McpOAuthAuthorizationRequiredError=class extends Error{};" +
    missing.map((name) => "function " + name + "(){}").join("");
  const run = new Function("require", stand_ins + code + ";init_client$3();init_manager$1();return McpManager;");
  return run(require);
}

async function main() {
  const McpManager = client();
  const { url, token, turns } = JSON.parse(process.env.GOAT_TEST_ASIDE_CLIENT);
  const headers = { Authorization: "Bearer " + token };
  const goat2 = { transport: "streamable-http", enabled: true, url, auth: { type: "headers", headers } };
  const open = () => new McpManager({ servers: { goat2 } }, { accountId: "0" });

  // Settings > refresh tools: a connection of its own, whose list every conversation uses.
  const refresh = open();
  const { tools, failures } = await refresh.listTools();
  await refresh.shutdown();
  const saved = { goat2: { tools: tools.map(({ tool }) => tool) } };

  // Each turn is a conversation with its own connection. All call at the same time.
  const conversations = turns.map((goatTurn) => ({ goatTurn, manager: open() }));
  const calls = conversations.map(async ({ goatTurn, manager }, n) => {
    const call = manager.initialize(saved).find((tool) => tool.name === "mcp__goat2__goat_call");
    const args = { outcome: "succeeded", summary: "conversation " + n };
    const input = { path: "thread.report_result", args, ...(goatTurn && { goatTurn }) };
    const answer = await call.execute(input, {});
    return answer.content.map((block) => block.text);
  });
  const answers = await Promise.all(calls);
  await Promise.all(conversations.map(({ manager }) => manager.shutdown()));
  console.log(JSON.stringify({ failures, tools: saved.goat2.tools, answers }));
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
