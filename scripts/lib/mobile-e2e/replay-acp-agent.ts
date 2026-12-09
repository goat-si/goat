#!/usr/bin/env node
// Replay (dev): a scripted ACP agent for isolated GOAT Dev hosts (scripts/mobile-paired-e2e.ts). It speaks ACP v1
// (newline-delimited JSON-RPC on stdio, the protocol goat2-engine-acp negotiates) and answers each session/prompt with
// the turn of its replay script whose "match" the prompt contains: thinking, streamed text, tool calls with output or
// screenshots. It reads no network and no credentials, so seeded threads look real on a phone at zero cost.
//
//   node scripts/lib/mobile-e2e/replay-acp-agent.ts --script <replay.json>
//
// REPLAY_CHUNK_DELAY_MS (default 25) spaces streamed chunks; a turn whose script sets "slow" uses 10x that, so a live
// turn streams visibly while a phone watches.
import * as fs from "node:fs";
import * as readline from "node:readline";
import { fileURLToPath } from "node:url";

export type ReplayStep =
  | { readonly thought: string }
  | { readonly text: string }
  | {
      readonly tool: {
        readonly id: string;
        readonly title: string;
        readonly kind?: string;
        readonly rawInput?: unknown;
        readonly output?: string;
        readonly image?: { readonly mimeType: string; readonly data: string };
        readonly status?: "completed" | "failed";
      };
    };

export interface ReplayTurn {
  /** Lowercase text the prompt must contain; absent matches every prompt. */
  readonly match?: string;
  readonly slow?: boolean;
  readonly steps: ReadonlyArray<ReplayStep>;
}

export interface ReplayScript {
  readonly turns: ReadonlyArray<ReplayTurn>;
}

export const REPLAY_MODEL_ID = "replay-dev";

/** The turn for a prompt: the first whose match it contains, else the first without a match. */
export function pickTurn(script: ReplayScript, prompt: string): ReplayTurn {
  const text = prompt.toLowerCase();
  return (
    script.turns.find((t) => t.match !== undefined && text.includes(t.match)) ??
    script.turns.find((t) => t.match === undefined) ?? {
      steps: [{ text: "Replay (dev) has no turn for this prompt." }],
    }
  );
}

/** Splits text into the streamed chunks a real agent sends (words with their spacing, a few at a time). */
export function chunks(text: string, size = 4): string[] {
  const words = text.match(/\S+\s*|\s+/g) ?? [];
  const out: string[] = [];
  for (let i = 0; i < words.length; i += size) out.push(words.slice(i, i + size).join(""));
  return out;
}

/** The session/update payloads one step sends, in order. */
export function stepUpdates(step: ReplayStep, size = 4): unknown[] {
  if ("thought" in step) {
    return chunks(step.thought, size).map((t) => ({ sessionUpdate: "agent_thought_chunk", content: { type: "text", text: t } }));
  }
  if ("text" in step) {
    return chunks(step.text, size).map((t) => ({ sessionUpdate: "agent_message_chunk", content: { type: "text", text: t } }));
  }
  const tool = step.tool;
  const content: unknown[] = [];
  if (tool.output !== undefined) content.push({ type: "content", content: { type: "text", text: tool.output } });
  if (tool.image !== undefined) content.push({ type: "content", content: { type: "image", ...tool.image } });
  return [
    {
      sessionUpdate: "tool_call",
      toolCallId: tool.id,
      title: tool.title,
      kind: tool.kind ?? "other",
      status: "in_progress",
      ...(tool.rawInput === undefined ? {} : { rawInput: tool.rawInput }),
    },
    { sessionUpdate: "tool_call_update", toolCallId: tool.id, status: tool.status ?? "completed", content },
  ];
}

/** The text of an ACP prompt (its text and resource blocks). */
export function promptText(params: unknown): string {
  const blocks = (params as { prompt?: unknown } | null)?.prompt;
  if (!Array.isArray(blocks)) return "";
  return blocks
    .map((b: { type?: string; text?: string; resource?: { text?: string } }) =>
      b?.type === "text" ? (b.text ?? "") : (b?.resource?.text ?? ""),
    )
    .join("\n");
}

type Write = (message: unknown) => void;

/** One agent over one stdio pair; resolves when its input ends. */
export function runAgent(script: ReplayScript, input: NodeJS.ReadableStream, write: Write, delayMs: number): Promise<void> {
  let sessions = 0;
  const cancelled = new Set<string>();
  const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
  const models = { currentModelId: REPLAY_MODEL_ID, availableModels: [{ modelId: REPLAY_MODEL_ID, name: "Replay (dev)" }] };
  const modes = { currentModeId: "code", availableModes: [{ id: "code", name: "Code" }] };
  const respond = (id: unknown, result: unknown) => write({ jsonrpc: "2.0", id, result });

  async function prompt(id: unknown, params: { sessionId?: string }) {
    const session = params.sessionId ?? "replay-session";
    cancelled.delete(session);
    const turn = pickTurn(script, promptText(params));
    const pause = turn.slow ? delayMs * 10 : delayMs;
    for (const step of turn.steps) {
      for (const update of stepUpdates(step)) {
        if (cancelled.has(session)) return respond(id, { stopReason: "cancelled" });
        write({ jsonrpc: "2.0", method: "session/update", params: { sessionId: session, update } });
        if (pause > 0) await sleep(pause);
      }
    }
    respond(id, { stopReason: "end_turn" });
  }

  return new Promise((resolve) => {
    const lines = readline.createInterface({ input });
    lines.on("line", (line) => {
      let message: { id?: unknown; method?: string; params?: Record<string, unknown> };
      try {
        message = JSON.parse(line);
      } catch {
        return;
      }
      const { id, method, params = {} } = message;
      if (method === undefined) return; // answers to requests this agent never sends
      switch (method) {
        case "initialize":
          return respond(id, {
            protocolVersion: Math.min(Number(params.protocolVersion ?? 1) || 1, 1),
            agentCapabilities: {
              loadSession: true,
              promptCapabilities: { image: true, embeddedContext: true },
              mcpCapabilities: { http: false, acp: false },
              sessionCapabilities: { resume: {} },
            },
            agentInfo: { name: "goat2-replay-dev", version: "1.0.0" },
            authMethods: [],
          });
        case "session/new":
          sessions += 1;
          return respond(id, { sessionId: "replay-" + process.pid + "-" + sessions, models, modes });
        case "session/load":
        case "session/resume":
          return respond(id, { models, modes });
        case "session/set_mode":
        case "session/set_model":
        case "session/set_config_option":
          return respond(id, {});
        case "session/prompt":
          void prompt(id, params as { sessionId?: string });
          return;
        case "session/cancel":
          cancelled.add(String(params.sessionId ?? ""));
          return;
        default:
          if (id !== undefined) write({ jsonrpc: "2.0", id, error: { code: -32601, message: "Method not found: " + method } });
      }
    });
    lines.on("close", () => resolve());
  });
}

function main(argv: ReadonlyArray<string>) {
  const at = argv.indexOf("--script");
  const file = at >= 0 ? argv[at + 1] : undefined;
  if (file === undefined) {
    process.stderr.write("usage: replay-acp-agent.ts --script <replay.json>\n");
    process.exit(2);
  }
  const script = JSON.parse(fs.readFileSync(file, "utf8")) as ReplayScript;
  const delay = Number(process.env.REPLAY_CHUNK_DELAY_MS ?? "25");
  void runAgent(script, process.stdin, (m) => process.stdout.write(JSON.stringify(m) + "\n"), Number.isFinite(delay) ? delay : 25).then(() =>
    process.exit(0),
  );
}

/** True when this module is the program node runs (both paths resolved, since worktrees can sit behind symlinks). */
export function isMain(moduleUrl: string, argv1: string | undefined): boolean {
  if (argv1 === undefined) return false;
  try {
    return fs.realpathSync(fileURLToPath(moduleUrl)) === fs.realpathSync(argv1);
  } catch {
    return false;
  }
}

if (isMain(import.meta.url, process.argv[1])) main(process.argv.slice(2));
