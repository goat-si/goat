// Supervisor-only fixture: isolate frame handling from the real wrapper handshake.
import { spawn } from "node:child_process";
import { existsSync, writeFileSync, writeSync } from "node:fs";
import { createInterface } from "node:readline";

const [helperFile, childFile, descendantFile, announcementFile] = process.argv.slice(2) as [string, string, string, string];
writeFileSync(helperFile, String(process.pid));
const descendant = `const fs=require('node:fs');if(process.env.FORGE_TEST_TOKEN!=='synthetic-group-token')process.exit(2);fs.writeFileSync(process.argv[1],String(process.pid));setInterval(()=>{},1000)`;
const script = `const fs=require('node:fs');if(process.env.FORGE_TEST_TOKEN!=='synthetic-group-token')process.exit(2);fs.writeFileSync(process.argv[1],String(process.pid));require('node:child_process').spawn(process.execPath,['-e',${JSON.stringify(descendant)},process.argv[2]],{stdio:'ignore'});setInterval(()=>{},1000)`;
createInterface({ input: process.stdin }).on("line", (line) => {
  const request = JSON.parse(line) as { id: number; method: string };
  if (request.method === "initialize") process.stdout.write(`${JSON.stringify({ id: request.id, result: { protocol: 1, driver: "fake" } })}\n`);
  else if (request.method === "pr.get") {
    const child = spawn(process.execPath, ["-e", script, childFile, descendantFile], {
      detached: true, stdio: "ignore", env: { FORGE_TEST_TOKEN: "synthetic-group-token" },
    });
    const timer = setInterval(() => {
      if (!existsSync(childFile) || !existsSync(descendantFile)) return;
      clearInterval(timer);
      writeFileSync(announcementFile, String(child.pid));
      writeSync(1, `${JSON.stringify({ processGroup: { state: "start", pgid: child.pid } })}\n`);
    }, 10);
  }
});
