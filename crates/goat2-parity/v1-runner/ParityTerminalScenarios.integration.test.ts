import { it } from "@effect/vitest";
import { TerminalAttachInput, TerminalOpenInput, TerminalResizeInput, TerminalWriteInput } from "@goat/contracts";
import * as McpProviderSessions from "@goat/provider-core/server/McpProviderSessions";
import * as NodeServices from "@goat/shared/testing/nodeServicesWithCrypto";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import * as ProcessRunner from "../../../processRunner.ts";
import { createManager } from "../../../terminal/Manager.testkit.ts";
import { terminalPayload, traceFromV1Terminal, v1DecodeRefusal, v1ManagerRefusal, v1ManagerTerminal } from "./traceFromV1Terminal.ts";

// Terminal frame scenarios (terminal_frame_bounds): each frame is decoded with the payload schema of
// the v1 RPC that carries it (rpc.ts:1805-1833: terminal.open, terminal.attach, terminal.write,
// terminal.resize), as v1's RPC server does before any handler runs. A frame that decodes goes to the
// terminal manager the way ws.ts:3022-3024 hands it on (write, resize with no attached viewer), built by
// v1's own testkit with a fake PTY (Manager.testkit.ts:180 createManager, FakePtyAdapter), so nothing
// spawns. An open skips ThreadWorkspaceService.prepareTerminal (terminalWorkspaceRpc.ts:23-24, which
// restores a removed worktree of a known thread; this driver has no thread store) and goes straight to
// TerminalManager.open, which checks the folder before anything else (Manager.ts:2162). A start step
// only names the thread: v1's terminal manager takes a thread id as given. An accepted subscribe
// would attach a live terminal, past the frame checks, and fails the run.
// The terminal a refusal names: for a manager failure, the terminalId v1's error carries
// (TerminalSessionLookupError, contracts terminal.ts:464-469); for a payload decode failure, which
// carries none, the terminal of the RPC call it answers (v1's RPC server replies to that request).
// An open names none, as on GOAT 2, where the core picks the id.
const threadIdOf = (alias: string) => "thread:parity:" + alias;
const schemas: Record<string, any> = {
  "terminal.write": TerminalWriteInput,
  "terminal.resize": TerminalResizeInput,
  "terminal.attach": TerminalAttachInput,
  "terminal.open": TerminalOpenInput,
};

it.live("runs the parity terminal scenario", () => Effect.scoped(Effect.gen(function* () {
  const dir = process.env.GOAT2_PARITY_SCENARIO!;
  const out = process.env.GOAT2_PARITY_OUT!;
  const scenario = JSON.parse(readFileSync(join(dir, "scenario.json"), "utf8"));
  const refusals: Array<{ thread: string; step: string; code: string; terminal?: string }> = [];
  const run = Effect.gen(function* () {
    const { manager, baseDir } = yield* createManager();
    // The thread's folder: the manager's own scoped temporary directory, which exists.
    const workspace = baseDir;
    for (const step of scenario.steps) {
      if (step.do === "start") continue;
      const { method, payload } = terminalPayload(step, threadIdOf(step.thread), workspace);
      const refuse = (code: string, detail: string, terminal: string | undefined) => {
        if (code === "other") console.error(step.id + ": unrecognised v1 refusal " + detail);
        const named = step.do === "terminal_open" || terminal === undefined ? {} : { terminal };
        refusals.push({ thread: step.thread, step: step.id, code, ...named });
      };
      const decoded = Schema.decodeUnknownExit(schemas[method] as any)(payload);
      if (Exit.isFailure(decoded)) {
        const error: any = Option.getOrUndefined(Cause.findErrorOption(decoded.cause));
        if (error?.issue === undefined) return yield* Effect.failCause(decoded.cause as any);
        refuse(v1DecodeRefusal(error.issue), String(error.issue), step.terminal);
        continue;
      }
      const input: any = decoded.value;
      let call: Effect.Effect<unknown, any>;
      if (method === "terminal.write") call = manager.write(input);
      else if (method === "terminal.resize") call = manager.resize(input, undefined);
      else if (method === "terminal.open") call = manager.open(input);
      else throw new Error("terminal runner: an accepted " + method + " (step " + step.id + ") would attach a live terminal; not driven");
      const exit = yield* Effect.exit(call);
      if (Exit.isSuccess(exit)) continue;
      const error: any = Option.getOrUndefined(Cause.findErrorOption(exit.cause));
      if (error === undefined) return yield* Effect.failCause(exit.cause);
      const tag = String(error._tag ?? "unknown_error");
      refuse(v1ManagerRefusal(tag), tag, v1ManagerTerminal(error));
    }
  });
  const exit = yield* Effect.exit(run);
  const trace = traceFromV1Terminal({ scenario, refusals, failure: Exit.isFailure(exit) ? Cause.pretty(exit.cause) : undefined });
  const tmp = out + "." + process.pid + ".tmp";
  writeFileSync(tmp, JSON.stringify(trace, null, 2) + "\n");
  renameSync(tmp, out);
}).pipe(Effect.provide(Layer.mergeAll(
  NodeServices.layer,
  McpProviderSessions.layer,
  ProcessRunner.layer.pipe(Layer.provide(NodeServices.layer)),
)))), 120_000);
