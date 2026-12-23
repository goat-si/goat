import type { LogLine } from "@goat2/contracts-rs";
import { describe, expect, it } from "vite-plus/test";

import { applyThreadEvents, emptyThreadState, projectGoat2Thread } from "../goat2/threadProjection.ts";

// Live repro 2026-12-06 00:22 KST: "하이" -> goat_send_to_user(result) -> the model closed its turn with
// "전송했습니다.", and both bubbles showed. The host owes that run no final answer once a session result went out
// (guards.rs run_finished), so the run's later assistant messages are turn-closing chatter.
const AT = "2026-12-06T00:22:00.000Z";
const THREAD = "bot-session";
const at = (seq: number) => new Date(Date.parse(AT) + seq * 1000).toISOString();

const line = <T extends LogLine["type"]>(
  seq: number,
  body: Omit<Extract<LogLine, { type: T }>, "v" | "seq" | "at"> & { readonly at?: string },
): LogLine => ({ ...body, v: 1, seq, at: body.at ?? at(seq) }) as LogLine;

const created = line<"thread.created">(1, {
  type: "thread.created",
  kind: "bot",
  title: "GOAT Bot",
  projectId: null,
  botId: "main",
  parent: null,
  engine: {
    providerInstanceId: "codex",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
    runtimeMode: "full-access",
    cwd: "/repo",
  },
  followUpMode: "steer",
} as never);
const accepted = (seq: number, inputId: string, text: string) =>
  line<"input.accepted">(seq, {
    type: "input.accepted",
    inputId,
    from: { kind: "user" },
    mode: "followup",
    text,
    clientRequestId: `k-${inputId}`,
  });
const started = (seq: number, runId: string, inputIds: string[]) =>
  line<"run.started">(seq, { type: "run.started", runId, generation: 1, engineRef: null, inputIds });
const notified = (seq: number, runId: string, kind: "ack" | "result", text: string, source = "session") =>
  line<"user.notified">(seq, { type: "user.notified", runId, kind, source, text } as never);

const logged = (lines: LogLine[]) => applyThreadEvents(emptyThreadState(THREAD), THREAD, lines);

describe("GOAT 2 bot chat after a delivered result", () => {
  it("marks a delivered result as the run's final answer, and an ack as not", () => {
    const items = projectGoat2Thread(
      logged([created, accepted(2, "in-1", "go"), started(3, "run-1", ["in-1"]), notified(4, "run-1", "ack", "On it."), notified(5, "run-1", "result", "Done.")]),
    ).visibleTurnItems.flatMap(({ item }) => (item.type === "assistant_message" ? [[item.text, item.phase ?? null]] : []));
    expect(items).toEqual([
      ["On it.", null],
      ["Done.", "final_answer"],
    ]);
  });

});
