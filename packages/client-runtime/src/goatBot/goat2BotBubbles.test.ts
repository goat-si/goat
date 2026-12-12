import type { LogLine } from "@goat2/contracts-rs";
import { describe, expect, it } from "vite-plus/test";

import {
  applyThreadEvents,
  emptyThreadState,
  projectGoat2Thread,
  type Goat2ThreadState,
} from "../goat2/threadProjection.ts";
import { goatBotItemReaders } from "./readers.ts";
import { buildGoatBotTimeline } from "./rows.ts";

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
const finished = (seq: number, runId: string) =>
  line<"run.finished">(seq, { type: "run.finished", runId, outcome: "completed" });
const notified = (seq: number, runId: string, kind: "ack" | "result", text: string, source = "session") =>
  line<"user.notified">(seq, { type: "user.notified", runId, kind, source, text } as never);
const steered = (seq: number, inputId: string, runId: string) =>
  line<"input.delivered">(seq, { type: "input.delivered", inputId, runId, as: "steer", outcome: "accepted" });
const baseItem = (seq: number, runId: string | null, id: string) => ({
  id,
  threadId: THREAD,
  runId,
  providerThreadId: null,
  providerTurnId: null,
  nativeItemRef: null,
  parentItemId: null,
  ordinal: seq,
  status: "completed",
  title: null,
  startedAt: at(seq),
  completedAt: at(seq),
  updatedAt: at(seq),
});
const answer = (seq: number, runId: string, id: string, text: string) =>
  line<"item.completed">(seq, {
    type: "item.completed",
    runId,
    item: { ...baseItem(seq, runId, id), type: "assistant_message", messageId: `m-${id}`, text, streaming: false },
    engineLocator: null,
  } as never);

function rows(state: Goat2ThreadState) {
  return buildGoatBotTimeline({
    visibleTurnItems: projectGoat2Thread(state, { environmentId: "goat2-mbp" }).visibleTurnItems,
    pendingInputs: [],
    readers: goatBotItemReaders,
    answerReferences: true,
    conversationOnly: true,
  });
}
const botTexts = (state: Goat2ThreadState) =>
  rows(state).flatMap((row) => (row.kind === "bot" ? [row.text] : []));
const live = (lines: LogLine[], streaming: Record<string, string>): Goat2ThreadState => ({
  ...applyThreadEvents(emptyThreadState(THREAD), THREAD, lines),
  streaming,
  streamKinds: Object.fromEntries(Object.keys(streaming).map((id) => [id, "assistant_text" as const])),
});
const logged = (lines: LogLine[]) => applyThreadEvents(emptyThreadState(THREAD), THREAD, lines);

describe("GOAT 2 bot chat after a delivered result", () => {
  const head = [created, accepted(2, "in-1", "하이"), started(3, "run-1", ["in-1"]), notified(4, "run-1", "result", "안녕하세요! GOAT입니다.")];

  it("hides the run's turn-closing chatter while it streams and once it completes", () => {
    expect(botTexts(live(head, { "a-9": "전송했" }))).toEqual(["안녕하세요! GOAT입니다."]);
    expect(botTexts(logged([...head, answer(6, "run-1", "a-9", "전송했습니다."), finished(7, "run-1")]))).toEqual([
      "안녕하세요! GOAT입니다.",
    ]);
  });

  it("marks a delivered result as the run's final answer, and an ack as not", () => {
    const items = projectGoat2Thread(
      logged([created, accepted(2, "in-1", "go"), started(3, "run-1", ["in-1"]), notified(4, "run-1", "ack", "On it."), notified(5, "run-1", "result", "Done.")]),
    ).visibleTurnItems.flatMap(({ item }) => (item.type === "assistant_message" ? [[item.text, item.phase ?? null]] : []));
    expect(items).toEqual([
      ["On it.", null],
      ["Done.", "final_answer"],
    ]);
  });

  it("keeps a direct reply as one bubble while it streams and after the run_finished mirror", () => {
    const direct = [created, accepted(2, "in-1", "Hello"), started(3, "run-1", ["in-1"])];
    expect(botTexts(live(direct, { "a-1": "Hey" }))).toEqual(["Hey"]);
    expect(
      botTexts(logged([...direct, answer(4, "run-1", "a-1", "Hey there!"), finished(5, "run-1"), notified(6, "run-1", "result", "Hey there!")])),
    ).toEqual(["Hey there!"]);
  });

  it("never hides a reply after an ack, and keeps every result bubble of a run", () => {
    expect(
      botTexts(logged([created, accepted(2, "in-1", "Check"), started(3, "run-1", ["in-1"]), notified(4, "run-1", "ack", "On it."), answer(5, "run-1", "a-1", "All checks pass.")])),
    ).toEqual(["On it.", "All checks pass."]);
    expect(
      botTexts(
        logged([
          created,
          accepted(2, "in-1", "Deploy"),
          started(3, "run-1", ["in-1"]),
          notified(4, "run-1", "result", "Staging passed."),
          notified(5, "run-1", "result", "Production is live."),
          answer(6, "run-1", "a-1", "Sent."),
          finished(7, "run-1"),
        ]),
      ),
    ).toEqual(["Staging passed.", "Production is live."]);
  });

  it("shows replies to a message steered in after the result", () => {
    const steer = [...head, answer(5, "run-1", "a-1", "전송했습니다."), accepted(6, "in-2", "날씨 어때?"), steered(7, "in-2", "run-1")];
    expect(botTexts(live(steer, { "a-2": "맑아" }))).toEqual(["안녕하세요! GOAT입니다.", "맑아"]);
    expect(botTexts(logged([...steer, answer(8, "run-1", "a-2", "맑아요.")]))).toEqual(["안녕하세요! GOAT입니다.", "맑아요."]);
  });

  it("only a session result hides later chatter; a host fallback line and the next run do not", () => {
    expect(
      botTexts(logged([created, accepted(2, "in-1", "Hi"), started(3, "run-1", ["in-1"]), notified(4, "run-1", "result", "Still working.", "fallback"), answer(5, "run-1", "a-1", "Done: all set.")])),
    ).toEqual(["Still working.", "Done: all set."]);
    expect(
      botTexts(logged([...head, finished(5, "run-1"), accepted(6, "in-2", "Next"), started(7, "run-2", ["in-2"]), answer(8, "run-2", "a-2", "Next answer.")])),
    ).toEqual(["안녕하세요! GOAT입니다.", "Next answer."]);
  });
});

describe("GOAT 2 bot chat Read receipt when the engine echoes the person's message", () => {
  // Muse / ACP / OpenCode pass an engine user_message through with the host input id; it replaces the projected
  // input row, so it must keep that input's run and read time even when the engine left them out.
  const echo = (seq: number, runId: string | null, inputId: string, text: string, completedAt: string | null, status = "completed") =>
    line<"item.completed">(seq, {
      type: "item.completed",
      runId: runId ?? "run-1",
      item: {
        ...baseItem(seq, runId, `engine-${inputId}`),
        status,
        completedAt,
        type: "user_message",
        createdBy: "user",
        creationSource: "provider",
        messageId: inputId,
        inputIntent: "turn_start",
        text,
        attachments: [],
      },
      engineLocator: null,
    } as never);
  const users = (state: Goat2ThreadState) =>
    rows(state).flatMap((row) => (row.kind === "user" ? [[row.text, row.delivery, row.showReceipt]] : []));

  it("reads the echoed message from run.started while the bot works and after it replies", () => {
    const working = [created, accepted(2, "in-1", "하이"), started(3, "run-1", ["in-1"]), echo(4, null, "in-1", "하이", null, "running")];
    expect(users(logged(working))).toEqual([["하이", { state: "read", readAt: at(3) }, true]]);
    expect(users(logged([...working, notified(5, "run-1", "result", "안녕하세요!"), finished(6, "run-1")]))).toEqual([
      ["하이", { state: "read", readAt: at(3) }, true],
    ]);
  });

  it("reads an echo with no input line in view from its own run", () => {
    expect(users(logged([created, started(3, "run-1", []), echo(4, null, "in-1", "ㅎㅇㅎㅇ", null)]))).toEqual([
      ["ㅎㅇㅎㅇ", { state: "read", readAt: at(4) }, true],
    ]);
  });

  it("never reads a message still queued or a steer the engine has not taken", () => {
    const state = logged([
      created,
      accepted(2, "in-1", "first"),
      started(3, "run-1", ["in-1"]),
      accepted(4, "in-2", "queued"),
      accepted(5, "in-3", "steer"),
      line<"input.steering">(6, { type: "input.steering", inputId: "in-3", runId: "run-1" }),
      notified(7, "run-1", "ack", "On it."),
    ]);
    const delivery = Object.fromEntries(rows(state).flatMap((row) => (row.kind === "user" ? [[row.text, row.delivery.state]] : [])));
    expect(delivery).toEqual({ first: "read", queued: "delivered", steer: "delivered" });
  });
});

describe("GOAT 2 bot chat html.render pages", () => {
  const page = (seq: number, runId: string, id: string, status = "completed") =>
    line<"item.completed">(seq, {
      type: "item.completed",
      runId,
      item: {
        ...baseItem(seq, runId, id),
        status,
        type: "dynamic_tool",
        toolName: "goat.goat_call",
        input: { path: "html.render" },
        outputOmitted: true,
        outputMeta: { htmlRender: { attachmentId: `page-${id}`, title: "Weekly report", height: 320 } },
      },
      engineLocator: null,
    } as never);

  it("keeps a page the bot made as an inline bot row, in order, grouped with its words", () => {
    const state = logged([
      created,
      accepted(2, "in-1", "Make a chart"),
      started(3, "run-1", ["in-1"]),
      page(4, "run-1", "h-1"),
      notified(5, "run-1", "result", "Here is the chart."),
      finished(6, "run-1"),
    ]);
    const shown = rows(state).flatMap((row) =>
      row.kind === "html-render"
        ? [[row.kind, row.render.attachmentId, row.render.title, row.groupPosition]]
        : row.kind === "day"
          ? []
          : [[row.kind, row.kind === "user" || row.kind === "bot" ? row.text : "", row.groupPosition]],
    );
    expect(shown).toEqual([
      ["user", "Make a chart", "single"],
      ["html-render", "page-h-1", "Weekly report", "first"],
      ["bot", "Here is the chart.", "last"],
    ]);
  });

  it("leaves out other tool work and a page that failed or is still being made", () => {
    const state = logged([
      created,
      accepted(2, "in-1", "Make a chart"),
      started(3, "run-1", ["in-1"]),
      page(4, "run-1", "h-1", "failed"),
      line<"item.completed">(5, {
        type: "item.completed",
        runId: "run-1",
        item: { ...baseItem(5, "run-1", "c-1"), type: "command_execution", input: "ls", output: "ok", exitCode: 0 },
        engineLocator: null,
      } as never),
    ]);
    expect(rows(state).filter((row) => row.kind === "html-render")).toEqual([]);
  });
});

describe("GOAT 2 bot chat artifacts", () => {
  const write = (
    seq: number,
    runId: string,
    id: string,
    call: { readonly toolName: string; readonly input: unknown; readonly outputMeta?: unknown; readonly output?: unknown },
    status = "completed",
  ) =>
    line<"item.completed">(seq, {
      type: "item.completed",
      runId,
      item: {
        ...baseItem(seq, runId, id),
        status,
        type: "dynamic_tool",
        toolName: call.toolName,
        input: call.input,
        ...(call.output === undefined
          ? { outputOmitted: true, outputMeta: call.outputMeta }
          : { output: call.output }),
      },
      engineLocator: null,
    } as never);
  const createArtifact = (seq: number, runId: string, id: string, version: number) =>
    write(seq, runId, id, {
      toolName: "goat.goat_call",
      input: { path: "artifact.create", args: { title: "Release notes", kind: "markdown" } },
      outputMeta: { artifact: { artifactId: "art_notes1", version, kind: "markdown", title: "Release notes" } },
    });
  const artifacts = (state: Goat2ThreadState) =>
    rows(state).flatMap((row) =>
      row.kind === "artifact" ? [[row.artifact.artifactId, row.artifact.title, row.artifact.version, row.groupPosition]] : [],
    );

  it("shows an artifact the bot wrote as a bot row naming its id, title and version", () => {
    const state = logged([
      created,
      accepted(2, "in-1", "Write the release notes"),
      started(3, "run-1", ["in-1"]),
      createArtifact(4, "run-1", "w-1", 1),
      notified(5, "run-1", "result", "Here they are."),
      finished(6, "run-1"),
    ]);
    expect(artifacts(state)).toEqual([["art_notes1", "Release notes", 1, "first"]]);
  });

  it("keeps one row per artifact in a run with its newest version, and reads a live result or an update's arguments", () => {
    const state = logged([
      created,
      accepted(2, "in-1", "Write and revise"),
      started(3, "run-1", ["in-1"]),
      createArtifact(4, "run-1", "w-1", 1),
      write(5, "run-1", "w-2", {
        toolName: "mcp__goat__goat_artifact_update",
        input: { artifactId: "art_notes1", expectedVersion: 1 },
        output: { structuredContent: { status: "ok", value: { artifact: { artifactId: "art_notes1", title: "Release notes" }, version: { version: 2 } } } },
      }),
      write(6, "run-1", "w-3", {
        toolName: "goat.goat_call",
        input: { path: "artifact.update", args: { artifactId: "art_plan22", expectedVersion: 4 } },
        outputMeta: {},
      }),
      finished(7, "run-1"),
    ]);
    expect(artifacts(state).map(([id, title, version]) => [id, title, version])).toEqual([
      ["art_notes1", "Release notes", 2],
      ["art_plan22", null, 5],
    ]);
  });

  it("leaves out a failed or unfinished write, another tool and an id that is not an artifact's", () => {
    const state = logged([
      created,
      accepted(2, "in-1", "Try"),
      started(3, "run-1", ["in-1"]),
      write(4, "run-1", "w-1", { toolName: "goat.goat_call", input: { path: "artifact.create", args: {} }, output: { isError: true } }),
      write(5, "run-1", "w-2", { toolName: "goat.goat_call", input: { path: "artifact.create", args: {} }, outputMeta: {} }, "in_progress"),
      write(6, "run-1", "w-3", { toolName: "goat.goat_call", input: { path: "thread.read", args: {} }, outputMeta: { artifact: { artifactId: "art_x", version: 1 } } }),
      write(7, "run-1", "w-4", { toolName: "goat.goat_call", input: { path: "artifact.create", args: {} }, outputMeta: { artifact: { artifactId: "javascript:alert(1)", version: 1 } } }),
    ]);
    expect(artifacts(state)).toEqual([]);
  });
});

describe("GOAT 2 bot chat with two messages in one run (review r1 P1)", () => {
  // The host answers each message the run carries; one result for the first does not answer the steered second.
  const head = [
    created,
    accepted(2, "in-1", "Check the deploy"),
    started(3, "run-1", ["in-1"]),
    accepted(4, "in-2", "Also the docs"),
    steered(5, "in-2", "run-1"),
    notified(6, "run-1", "result", "Deploy is green."),
  ];

  it("keeps the reply to a message steered in before the first result, live and completed", () => {
    expect(botTexts(live(head, { "a-2": "Docs are" }))).toEqual(["Deploy is green.", "Docs are"]);
    expect(botTexts(logged([...head, answer(7, "run-1", "a-2", "Docs are updated.")]))).toEqual([
      "Deploy is green.",
      "Docs are updated.",
    ]);
  });

  it("hides the closing words once both messages have a result, and marks only that result final", () => {
    const both = logged([...head, notified(7, "run-1", "result", "Docs are updated."), answer(8, "run-1", "a-3", "Sent.")]);
    expect(botTexts(both)).toEqual(["Deploy is green.", "Docs are updated."]);
    const phases = projectGoat2Thread(both).visibleTurnItems.flatMap(({ item }) =>
      item.type === "assistant_message" ? [[item.text, item.phase ?? null]] : [],
    );
    expect(phases).toEqual([
      ["Deploy is green.", null],
      ["Docs are updated.", "final_answer"],
    ]);
  });

  it("a child's report steered in is owed nothing", () => {
    const child = line<"input.accepted">(4, {
      type: "input.accepted",
      inputId: "c-1",
      from: { kind: "child", threadId: "t-child" },
      mode: "followup",
      text: "child done",
      clientRequestId: "k-c-1",
    } as never);
    const state = logged([
      created,
      accepted(2, "in-1", "Run it"),
      started(3, "run-1", ["in-1"]),
      child,
      steered(5, "c-1", "run-1"),
      notified(6, "run-1", "result", "All done."),
      answer(7, "run-1", "a-1", "Sent."),
    ]);
    expect(botTexts(state)).toEqual(["All done."]);
  });
});

describe("GOAT 2 bot chat when the start of a long run is trimmed (review r2 P1)", () => {
  const tool = (seq: number) =>
    line<"item.completed">(seq, {
      type: "item.completed",
      runId: "run-1",
      item: { ...baseItem(seq, "run-1", `c-${seq}`), type: "command_execution", input: "ls", output: "ok", exitCode: 0 },
      engineLocator: null,
    } as never);
  const work = Array.from({ length: 650 }, (_, index) => tool(4 + index));
  const head = [
    created,
    accepted(2, "in-1", "Check the deploy"),
    started(3, "run-1", ["in-1"]),
    ...work,
    accepted(700, "in-2", "Also the docs"),
    steered(701, "in-2", "run-1"),
    notified(702, "run-1", "result", "Deploy is green."),
  ];

  it("still owes the steered message its reply after run.started left the kept lines", () => {
    const capped = logged([...head, answer(703, "run-1", "a-2", "Docs are updated.")]);
    expect(capped.lines.some((entry) => entry.type === "run.started")).toBe(false);
    expect(botTexts(capped)).toContain("Docs are updated.");
    expect(botTexts(live(head, { "a-2": "Docs are" }))).toContain("Docs are");
  });

  it("hides the closing words once the steered message has its result too", () => {
    const done = logged([...head, notified(703, "run-1", "result", "Docs are updated."), answer(704, "run-1", "a-3", "Sent.")]);
    expect(botTexts(done)).not.toContain("Sent.");
  });

  it("never hides words of a run whose start is not in view at all", () => {
    const partial = logged([created, notified(5, "run-9", "result", "Done."), answer(6, "run-9", "a-1", "Here is more detail.")]);
    expect(botTexts(partial)).toEqual(["Done.", "Here is more detail."]);
  });
});
