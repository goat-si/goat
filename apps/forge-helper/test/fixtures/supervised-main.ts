// Trusted integration fixture: controls are command-line arguments, never protocol methods.
import { spawn } from "node:child_process";
import { appendFileSync, existsSync } from "node:fs";

import { FakeForgeDriver } from "../../src/fake.ts";
import { createFramer } from "../../src/framer.ts";
import { createServer } from "../../src/server.ts";
import { ForgeError, type ErrorCode, type Pause } from "../../src/protocol.ts";
import { parseFakeOptions } from "../../src/validation.ts";

interface FixtureConfig {
  eventFile?: string;
  delayMs?: number;
  initializeDelayMs?: number;
  initializeReleaseFile?: string;
  crashOnGet?: boolean | number;
  holdStdoutMs?: number;
  extended?: boolean;
  errorCode?: ErrorCode;
  frameFile?: string;
  providerReleaseFile?: string;
  readReleaseFile?: string;
  pauseMode?: Pause["mechanism"];
}
const index = process.argv.indexOf("--config");
const config: FixtureConfig = index < 0 ? {} : JSON.parse(process.argv[index + 1] ?? "{}");
const event = (name: string, extra: object = {}) => {
  if (config.eventFile !== undefined) appendFileSync(config.eventFile, `${JSON.stringify({ event: name, pid: process.pid, ...extra })}\n`);
};
event("spawn");
let initialId: number | undefined;
const server = createServer({
  makeDriver: (name, seed) => {
    if (name !== "fake") return undefined;
    event("initialize");
    const fake = new FakeForgeDriver({
      ...parseFakeOptions(seed),
      delayMs: config.delayMs ?? 0,
      onCall: (key) => {
        event("call", { number: key.number });
        if (config.crashOnGet === true || config.crashOnGet === key.number) {
          if ((config.holdStdoutMs ?? 0) > 0) {
            const descendant = spawn(process.execPath, ["-e", "setTimeout(() => {}, Number(process.argv[1]))", String(config.holdStdoutMs)], {
              stdio: ["ignore", "inherit", "ignore"],
            });
            descendant.unref();
          }
          process.exit(17);
        }
      },
      onCancel: (key) => event("cancel", { number: key.number }),
    });
    if (!config.extended && config.readReleaseFile === undefined) return fake;
    if (!config.extended) return {
      async getPullRequest(key, signal) {
        const result = await fake.getPullRequest(key, signal);
        while (!existsSync(config.readReleaseFile!)) {
          if (signal.aborted) throw new ForgeError("cancelled");
          await new Promise((resolve) => setTimeout(resolve, 5));
        }
        return result;
      },
    };
    const pauses = new Map<string, Pause[]>();
    const nameOf = (account: string | null | undefined) => account ?? "";
    return {
      async restorePauses(credential, incoming) {
        pauses.set(nameOf(credential.account), [...incoming]);
        event("restored", { account: credential.account, mechanisms: incoming.map((p) => p.mechanism) });
      },
      async pauseUpdates(credential) { return pauses.get(nameOf(credential.account)) ?? []; },
      getPullRequest: async (key, signal, context) => {
        if (config.errorCode !== undefined) throw new ForgeError(config.errorCode);
        const account = nameOf(context.credential?.account);
        const active = pauses.get(account)?.find((p) => p.until > Date.now());
        if (active) throw new ForgeError("rate_limited", active.until);
        if (config.pauseMode && account === "account-a" && key.number === 1) {
          const until = Date.now() + 120_000;
          pauses.set(account, [{ mechanism: config.pauseMode, until }]);
          if (config.pauseMode === "rate-limit-backoff") {
            event("call", { number: key.number });
            throw new ForgeError("rate_limited", until);
          }
        }
        return fake.getPullRequest(key, signal);
      },
      getPullRequestDetail: async (key, signal, context) => {
        if (config.errorCode !== undefined) throw new ForgeError(config.errorCode);
        const summary = await fake.getPullRequest(key, signal);
        return { summary, body: context.credential?.account ?? "unknown", headSha: "abc123",
          reviewers: [{ login: "reviewer", name: null, avatarUrl: null }],
          checks: [{ name: "build", status: "success", description: null, url: null }],
          mergeCapabilities: { merge: true, squash: true, rebase: false } };
      },
      getProviderStatus: async (context, signal) => {
        if (config.errorCode !== undefined) throw new ForgeError(config.errorCode);
        event("providers");
        while (config.providerReleaseFile !== undefined && !existsSync(config.providerReleaseFile)) {
          if (signal.aborted) throw new ForgeError("cancelled");
          await new Promise((resolve) => setTimeout(resolve, 5));
        }
        return [{ kind: "github", label: "GitHub", status: "available", version: null,
          installHint: "Install GitHub CLI", detail: null,
          auth: { status: "authenticated", account: context.credential?.account ?? null, host: "github.com", detail: null } }];
      },
    };
  },
  write: (line, done) => {
    const frame = JSON.parse(line) as { id: number };
    const output = () => process.stdout.write(`${line}\n`, done);
    if (frame.id !== initialId || (config.initializeDelayMs === undefined && config.initializeReleaseFile === undefined)) {
      output();
      return;
    }
    const release = () => {
      if (config.initializeReleaseFile !== undefined && !existsSync(config.initializeReleaseFile)) {
        setTimeout(release, 5);
        return;
      }
      output();
    };
    setTimeout(release, config.initializeDelayMs ?? 0);
  },
  diagnostic: (message) => process.stderr.write(`fixture: ${message}\n`),
  stopInput: () => process.stdin.pause(),
  exit: (code) => process.exit(code),
});
const framer = createFramer((line) => {
  if (config.frameFile !== undefined) appendFileSync(config.frameFile, `${line}\n`);
  try {
    const frame = JSON.parse(line) as { id?: number; method?: string };
    if (frame.method === "initialize" && typeof frame.id === "number") initialId = frame.id;
  } catch { /* The server handles malformed fixture input. */ }
  server.handleLine(line);
}, (message) => process.stderr.write(`fixture: ${message}\n`));
process.stdin.on("data", (chunk: Buffer) => framer.feed(chunk));
process.stdin.on("end", () => { framer.end(); void server.close(); });
process.stdin.on("error", () => process.exit(1));
