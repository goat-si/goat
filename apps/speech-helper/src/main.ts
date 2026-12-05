// Speech helper entry: stdin/stdout JSON lines (PROTOCOL.md), one request at a time.
import { createRequire, findPackageJSON } from "node:module";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { parseRequest, serializeReply, SpeechHelper, type SpeechModule, type SpeechReply } from "./helper.ts";

/** transcribe-cpp has an import-only export; load its disk entry with require, as GOAT 1 does (native.ts:137-160). */
async function loadSpeechModule(acceleration: "auto" | "cpu"): Promise<SpeechModule> {
  // GOAT 1 native.ts:214: a CPU load must not even initialize the GPU backends.
  if (acceleration === "cpu") process.env["TRANSCRIBE_BACKENDS"] = "cpu";
  const packagePath = findPackageJSON("transcribe-cpp", import.meta.url);
  if (!packagePath) throw new Error("The native speech package is unavailable.");
  return createRequire(packagePath)(join(dirname(packagePath), "dist/index.js")) as SpeechModule;
}

const helper = new SpeechHelper(loadSpeechModule);
const write = (reply: SpeechReply) => {
  process.stdout.write(serializeReply(reply) + "\n");
};

let queue = Promise.resolve();
const lines = createInterface({ input: process.stdin, crlfDelay: Infinity });
lines.on("line", (line) => {
  if (!line.trim()) return;
  queue = queue.then(async () => {
    const request = parseRequest(line);
    if ("invalid" in request) write({ id: request.id, ok: false, error: "Invalid speech request." });
    else write(await helper.handle(request));
  });
});
// Exit teardown under in-flight native inference crashes, so a helper holding a model terminates without it
// (GOAT 1 native.ts:120-121); one that never loaded a model (a probe) exits normally.
lines.on("close", () => {
  void queue.finally(() => {
    if (helper.holdsModel) process.kill(process.pid, "SIGKILL");
    else process.exit(0);
  });
});
