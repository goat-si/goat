// Trusted Rust-supervisor fixture: run the actual process port with a synthetic credential.
import { writeFileSync, existsSync } from "node:fs";
import { createInterface } from "node:readline";
import * as Effect from "effect/Effect";
import { makeProcess } from "../../src/host/process.ts";

const [helperFile, childFile, descendantFile, retireFile, groupFile, mode] = process.argv.slice(2) as [string, string, string, string, string, string];
writeFileSync(helperFile, String(process.pid));
const port = makeProcess({ beforeHandoff: async (pid) => {
  writeFileSync(groupFile, String(pid));
  if (mode === "before") await new Promise<void>(() => {});
} });
const descendant = "const fs=require('node:fs');const p=process.ppid;process.send('ready');const t=setInterval(()=>{if(process.ppid!==p){clearInterval(t);if(process.env.FORGE_TEST_TOKEN!=='synthetic-provider-token')process.exit(2);fs.writeFileSync(process.argv[1],String(process.pid));setInterval(()=>{},1000)}},10)";
const middle = `require('node:child_process').spawn(process.execPath,['-e',${JSON.stringify(descendant)},process.argv[1]],{stdio:['ignore','inherit','inherit','ipc']}).on('message',()=>process.exit())`;
const script = `
  const fs = require('node:fs');
  const { spawn } = require('node:child_process');
  if (process.env.FORGE_TEST_TOKEN !== 'synthetic-provider-token') process.exit(2);
  fs.writeFileSync(process.argv[1], String(process.pid));
  spawn(process.execPath, ['-e', ${JSON.stringify(middle)}, process.argv[2]], {stdio:'inherit'});
  setInterval(()=>{},1000);
`;
const send = (value: unknown) => process.stdout.write(`${JSON.stringify(value)}\n`);
createInterface({ input: process.stdin }).on("line", (line) => {
  const request = JSON.parse(line) as { id: number; method: string };
  if (request.method === "initialize") send({ id: request.id, result: { protocol: 1, driver: "fake" } });
  else if (request.method === "pr.get") {
    void Effect.runPromise(port.run({ operation: "fixture", command: process.execPath,
      args: ["-e", script, childFile, descendantFile], cwd: process.cwd(),
      env: { FORGE_TEST_TOKEN: "synthetic-provider-token" }, timeoutMs: 600_000 })).catch(() => {});
    const timer = setInterval(() => {
      if (existsSync(retireFile)) { clearInterval(timer); process.stdout.write("invalid-json\n"); }
    }, 10);
  }
});
