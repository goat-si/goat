// Scripted engine for driver tests. Input text picks the behaviour:
//   "crash"   emits one delta, then the process exits 70 (a real crash, no exited event)
//   "hang"    never finishes until interrupted
//   "ask"     opens a question; the answer text is echoed
//   "approve" opens an approval; the outcome is echoed
//   "fail"    the turn fails
//   anything else echoes "echo: <text>" in two deltas
//   "think"   streams reasoning (content_delta reasoning_text) on its own item, then echoes
//   "offer"   echoes, then holds a continuation under "<turnId>:wake" (continuation_requested)
//   "offer-withdraw"  offers a continuation and withdraws it again
//   "session-ask"  opens a request outside the turn (session_request_opened "session-ask"); the
//             answer closes it after the turn has ended
// turn.continue runs a held continuation as a turn echoing its text; an unknown key is declined.
// A steer during a turn is accepted and appended to the final message. When the turn ends, its
// steers are reported with steer_updated: completed if the turn finished, cancelled otherwise.
// A steer with the text "crash" is accepted, then the process exits 70 without settling it.
// launch.env GOAT2_FAKE_STEERS_CANCELLED_ON_EXIT=1 declares unreadSteersCancelledOnExit.
// session.set_config is supported unless launch.env GOAT2_FAKE_NO_SET_CONFIG=1; after it, echoes
// end with " [model: <model>, mode: <runtimeMode>]".
// "inspect-mode" answers "mode: <runtimeMode>" with the runtime mode initialize received.
// "inspect-instructions" answers "instructions: <appendSystemPrompt>" ("none" without one): the
// instructions initialize sent, or the last session.withdraw_memory replacement. That request
// fails when the helper runs with GOAT2_FAKE_WITHDRAW=fail.
import type { ProviderUsageSnapshot } from "@goat2/contracts-rs";
import { readFile, rename, writeFile } from "node:fs/promises";
import type { EngineHost, EngineModule, EngineSession } from "../engine.ts";
import { assistantMessage, item, reasoning } from "../items.ts";
import {
  HelperError,
  type EngineInput,
  type ExternalMcpServer,
  type InitializeParams,
  type InitializeSkills,
  type Instructions,
  type RequestAnswer,
  type SteerResult,
  type TurnSettings,
  type TurnStartResult,
} from "../protocol.ts";

const DRIVER = "fake";

interface ActiveTurn {
  readonly turnId: string;
  readonly steered: string[];
  readonly steeredIds: string[];
  interrupted: boolean;
  wake: (() => void) | undefined;
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

class FakeSession implements EngineSession {
  readonly engineRef: string;
  readonly #host: EngineHost;
  #turns = 0;
  #active: ActiveTurn | undefined;
  readonly #requests = new Map<string, (answer: RequestAnswer) => void>();
  readonly #continuations = new Map<string, string>();
  #config: TurnSettings | undefined;
  readonly setConfig?: (settings: TurnSettings) => Promise<void>;

  readonly unreadSteersCancelledOnExit: boolean;
  readonly #initialMode: string;
  readonly #externalMcpServers: ReadonlyArray<ExternalMcpServer>;
  readonly #skills: InitializeSkills | null;
  #instructions: Instructions | null;

  constructor(
    engineRef: string,
    host: EngineHost,
    allowSetConfig: boolean,
    unreadSteersCancelledOnExit = false,
    initialMode = "",
    externalMcpServers: ReadonlyArray<ExternalMcpServer> = [],
    skills: InitializeSkills | null = null,
    instructions: Instructions | null = null,
  ) {
    this.#instructions = instructions;
    this.engineRef = engineRef;
    this.#initialMode = initialMode;
    this.#externalMcpServers = externalMcpServers;
    this.#skills = skills;
    this.unreadSteersCancelledOnExit = unreadSteersCancelledOnExit;
    this.#host = host;
    if (allowSetConfig) {
      this.setConfig = async (settings) => {
        this.#config = settings;
      };
    }
  }

  async startTurn(inputs: ReadonlyArray<EngineInput>): Promise<TurnStartResult> {
    if (this.#active !== undefined) {
      return { status: "declined", reason: "a turn is already running" };
    }
    this.#turns += 1;
    const turn: ActiveTurn = {
      turnId: `turn-${this.#turns}`,
      steered: [],
      steeredIds: [],
      interrupted: false,
      wake: undefined,
    };
    this.#active = turn;
    const files = inputs.flatMap((input) => input.attachments.map((attachment) => attachment.path ?? "missing"));
    const text = inputs.map((input) => input.text).join("\n") + (files.length === 0 ? "" : ` [files: ${files.join(", ")}]`);
    setImmediate(() => {
      void this.#run(turn, text).catch((cause) => this.#host.fail(String(cause)));
    });
    return { status: "accepted", turnId: turn.turnId };
  }

  async withdrawMemory(instructions: Instructions | null): Promise<void> {
    if (process.env["GOAT2_FAKE_WITHDRAW"] === "fail") throw new HelperError("transport", "fake withdrawal failure");
    this.#instructions = instructions;
  }

  async steer(turnId: string, inputs: ReadonlyArray<EngineInput>): Promise<SteerResult> {
    const turn = this.#active;
    if (turn === undefined || turn.turnId !== turnId) {
      return { status: "declined", reason: "no running turn with that id" };
    }
    turn.steered.push(...inputs.map((input) => input.text));
    turn.steeredIds.push(...inputs.map((input) => input.inputId));
    if (inputs.some((input) => input.text === "crash")) {
      // After the accepted reply is written, exit without settling the steer (a real crash).
      setImmediate(() => process.stdout.write("", () => process.exit(70)));
    }
    return { status: "accepted" };
  }

  async interrupt(turnId: string): Promise<void> {
    const turn = this.#active;
    if (turn === undefined || turn.turnId !== turnId) return;
    turn.interrupted = true;
    turn.wake?.();
  }

  async answerRequest(key: string, answer: RequestAnswer): Promise<void> {
    if (key === "session-ask") {
      this.#host.emit({ type: "request_closed", key });
      return;
    }
    const resolve = this.#requests.get(key);
    if (resolve === undefined) throw new HelperError("bad_request", `no open request ${key}`);
    this.#requests.delete(key);
    resolve(answer);
  }

  async startContinuation(key: string, inputs: ReadonlyArray<EngineInput>, _settings: TurnSettings): Promise<TurnStartResult> {
    const text = this.#continuations.get(key);
    if (text === undefined) return { status: "declined", reason: "continuation no longer available" };
    this.#continuations.delete(key);
    const input = inputs[0] ?? { inputId: `continue-${key}`, text, attachments: [] };
    return this.startTurn([{ ...input, text }]);
  }

  async shutdown(): Promise<void> {
    const turn = this.#active;
    if (turn !== undefined) {
      turn.interrupted = true;
      turn.wake?.();
    }
  }

  async #run(turn: ActiveTurn, text: string): Promise<void> {
    const host = this.#host;
    const base = (id: string) => ({ id, turnId: turn.turnId, driver: DRIVER, nativeId: id, now: host.now() });
    const messageId = `${turn.turnId}:message`;
    const finish = (outcome: { type: "done" } | { type: "failed"; reason: string } | { type: "interrupted" }) => {
      this.#active = undefined;
      if (turn.steeredIds.length > 0) {
        host.emit({
          type: "steer_updated",
          turnId: turn.turnId,
          inputIds: [...turn.steeredIds],
          status:
            outcome.type === "done"
              ? { type: "completed" }
              : { type: "cancelled", reason: `the turn ended (${outcome.type}) before the steer was read` },
        });
      }
      host.emit({ type: "turn_finished", turnId: turn.turnId, outcome });
    };
    const waitForInterrupt = () =>
      new Promise<void>((resolve) => {
        if (turn.interrupted) return resolve();
        turn.wake = resolve;
      });

    let reply: string;
    switch (text.trim()) {
      case "offer":
      case "offer-withdraw": {
        const key = `${turn.turnId}:wake`;
        this.#continuations.set(key, "background finished");
        host.emit({ type: "continuation_requested", key, text: "background finished" });
        if (text.trim() === "offer-withdraw") {
          this.#continuations.delete(key);
          host.emit({ type: "continuation_withdrawn", key });
        }
        reply = `echo: ${text.trim()}`;
        host.emit({ type: "text_delta", turnId: turn.turnId, itemId: messageId, text: reply });
        break;
      }
      case "session-ask":
        host.emit({ type: "session_request_opened", key: "session-ask", itemId: null, kind: "question", summary: "Background question", item: null });
        reply = "echo: session-ask";
        host.emit({ type: "text_delta", turnId: turn.turnId, itemId: messageId, text: reply });
        break;
      case "provider-usage":
      case "provider-usage-empty-id":
        host.emit({
          type: "provider_usage",
          usage: {
            providerInstanceId: text.trim() === "provider-usage-empty-id" ? "" : "muse-custom",
            checkedAt: host.now(),
            windows: [
              {
                id: "session",
                kind: "session",
                label: "Session",
                usedPercent: 42,
                resetsAt: "2026-12-01T00:00:00.000Z",
                windowDurationMins: 300,
              },
            ],
          },
        });
        reply = `echo: ${text.trim()}`;
        host.emit({ type: "text_delta", turnId: turn.turnId, itemId: messageId, text: reply });
        break;
      case "think": {
        const reasoningId = `${turn.turnId}:reasoning`;
        for (const part of ["weighing ", "options"]) {
          host.emit({ type: "content_delta", turnId: turn.turnId, itemId: reasoningId, streamKind: "reasoning_text", text: part });
        }
        host.emit({
          type: "item_completed",
          turnId: turn.turnId,
          item: reasoning(base(reasoningId), "weighing options"),
          locator: { turnId: turn.turnId, itemId: reasoningId },
        });
        reply = "echo: think";
        host.emit({ type: "text_delta", turnId: turn.turnId, itemId: messageId, text: reply });
        break;
      }
      case "crash":
        host.emit({ type: "text_delta", turnId: turn.turnId, itemId: messageId, text: "about to crash" });
        await sleep(20);
        process.exit(70);
        return;
      case "hang":
        await waitForInterrupt();
        return finish({ type: "interrupted" });
      case "fail":
        return finish({ type: "failed", reason: "fake failure" });
      case "ask":
      case "approve": {
        const key = `${turn.turnId}:request`;
        const question = text.trim() === "ask";
        const answered = new Promise<RequestAnswer>((resolve) => this.#requests.set(key, resolve));
        host.emit({
          type: "request_opened",
          turnId: turn.turnId,
          key,
          itemId: key,
          kind: question ? "question" : "approval",
          summary: question ? "Pick a color" : "Run ls?",
          item: question
            ? item({ ...base(key), status: "waiting", completedAt: null }, "user_input_request", {
                requestId: key,
                questions: [{ id: "color", header: "Color", question: "Pick a color", options: [] }],
              } as never)
            : item({ ...base(key), status: "waiting", completedAt: null }, "approval_request", {
                requestId: key,
                requestKind: "command",
                prompt: "ls",
              } as never),
        });
        const outcome = await Promise.race([answered, waitForInterrupt().then(() => undefined)]);
        if (outcome === undefined) {
          this.#requests.delete(key);
          host.emit({ type: "request_closed", key });
          return finish({ type: "interrupted" });
        }
        reply = question ? `answer: ${outcome.text ?? JSON.stringify(outcome.answers ?? {})}` : `approval: ${outcome.outcome}`;
        break;
      }
      default: {
        const config = this.#config;
        reply = text === "inspect-mode" ? `mode: ${this.#initialMode}` :
          text === "inspect-external-mcp" ? `external-mcp: ${JSON.stringify(this.#externalMcpServers)}` :
          text === "inspect-skills" ? `skills: ${JSON.stringify(this.#skills)}` :
          text === "inspect-instructions" ? `instructions: ${this.#instructions?.appendSystemPrompt ?? "none"}` :
          `echo: ${text}` +
          (config === undefined ? "" : ` [model: ${config.modelSelection.model}, mode: ${config.runtimeMode}]`);
        const half = Math.ceil(reply.length / 2);
        host.emit({ type: "text_delta", turnId: turn.turnId, itemId: messageId, text: reply.slice(0, half) });
        await sleep(5);
        host.emit({ type: "text_delta", turnId: turn.turnId, itemId: messageId, text: reply.slice(half) });
        host.emit({
          type: "token_usage",
          turnId: turn.turnId,
          usage: { usedTokens: reply.length, inputTokens: text.length, outputTokens: reply.length },
        });
      }
    }
    await sleep(5);
    if (turn.interrupted) return finish({ type: "interrupted" });
    const steered = turn.steered.length === 0 ? "" : `\nsteered: ${turn.steered.join(" | ")}`;
    host.emit({
      type: "item_completed",
      turnId: turn.turnId,
      item: assistantMessage(base(messageId), reply + steered),
      locator: { turnId: turn.turnId, itemId: messageId },
    });
    finish({ type: "done" });
  }
}

export const fakeEngine: EngineModule = {
  async probe(params, host) {
    // GOAT2_FAKE_PROBE_FILE names a JSON file {status?, capabilities?, usage?, usageClear?} read at each probe, so one
    // factory can see different answers; GOAT2_FAKE_PROBE_CAPABILITIES is a fixed capabilities JSON.
    const file = process.env["GOAT2_FAKE_PROBE_FILE"];
    const scripted = file === undefined
      ? {}
      : (JSON.parse(await readFile(file, "utf8")) as {
          status?: string;
          capabilities?: unknown;
          usage?: ProviderUsageSnapshot | null;
          usageClear?: boolean;
        });
    const fixed = process.env["GOAT2_FAKE_PROBE_CAPABILITIES"];
    const capabilities = scripted.capabilities ?? (fixed === undefined ? undefined : JSON.parse(fixed));
    const envUsage = params.launch?.env?.["GOAT2_FAKE_PROBE_USAGE"] ?? process.env["GOAT2_FAKE_PROBE_USAGE"];
    const usage = scripted.usage !== undefined ? scripted.usage : envUsage === undefined ? undefined : (JSON.parse(envUsage) as ProviderUsageSnapshot);
    const usageClear =
      scripted.usageClear === true ||
      params.launch?.env?.["GOAT2_FAKE_PROBE_USAGE_CLEAR"] === "1" ||
      process.env["GOAT2_FAKE_PROBE_USAGE_CLEAR"] === "1";
    // GOAT2_FAKE_PROBE_CATALOG: raw JSON merged into the answer (skills / slashCommands / catalogError), malformed on purpose in tests.
    const catalog = process.env["GOAT2_FAKE_PROBE_CATALOG"];
    return {
      installed: true,
      // An instance probe (EngineFactory::probe_instance) passes its launch settings.
      version: params.launch?.env?.["GOAT2_FAKE_PROBE_VERSION"] ?? "0.0.0-fake",
      status: (scripted.status ?? "ready") as "ready",
      auth: { status: "authenticated" },
      models: [{ slug: "fake-model", name: "Fake", isCustom: false, capabilities: null }],
      checkedAt: host.now(),
      ...(capabilities === undefined ? {} : { capabilities }),
      ...(usage === undefined ? {} : { usage }),
      ...(usageClear ? { usageClear: true } : {}),
      ...(catalog === undefined ? {} : (JSON.parse(catalog) as object)),
    };
  },
  async start(params: InitializeParams, host: EngineHost): Promise<EngineSession> {
    if (params.launch?.env?.["GOAT2_FAKE_START_FAIL"] === "1") {
      throw new HelperError("start_failed", "fake start failure");
    }
    const allowSetConfig = params.launch?.env?.["GOAT2_FAKE_NO_SET_CONFIG"] !== "1";
    const cancelledOnExit = params.launch?.env?.["GOAT2_FAKE_STEERS_CANCELLED_ON_EXIT"] === "1";
    return new FakeSession(params.resume ?? `fake-${params.threadId}`, host, allowSetConfig, cancelledOnExit, params.runtimeMode, params.externalMcpServers ?? [], params.skills ?? null, params.instructions ?? null);
  },
  async generateText(params, _host, signal) {
    const pidFile = params.launch?.env?.["GOAT2_FAKE_TEXT_PID_FILE"];
    if (pidFile) {
      const tmp = `${pidFile}.tmp`;
      await writeFile(tmp, String(process.pid), "utf8");
      await rename(tmp, pidFile);
    }
    const recordFile = params.launch?.env?.["GOAT2_FAKE_TEXT_RECORD_FILE"];
    if (recordFile) {
      await writeFile(
        recordFile,
        JSON.stringify({
          model: params.model,
          reasoningEffort: params.reasoningEffort,
          prompt: params.prompt,
          outputSchema: params.outputSchema,
          cwd: params.cwd,
          timeoutMs: params.timeoutMs,
          instanceId: params.instanceId ?? null,
        }),
        "utf8",
      );
    }
    const mode = params.launch?.env?.["GOAT2_FAKE_TEXT_MODE"] ?? "ok";
    if (mode === "refused") {
      throw new HelperError("refused", "Fake provider refused text generation.");
    }
    if (mode === "fail") {
      throw new HelperError("transport", "Fake provider text generation failed.");
    }
    if (mode === "hang") {
      await new Promise<void>((_, reject) => {
        const onAbort = () => reject(new HelperError("transport", "Fake provider request cancelled."));
        if (signal.aborted) {
          onAbort();
          return;
        }
        signal.addEventListener("abort", onAbort, { once: true });
      });
    }
    const raw = params.launch?.env?.["GOAT2_FAKE_TEXT_ANSWER"];
    if (raw !== undefined) {
      return { value: JSON.parse(raw) as unknown };
    }
    return { value: { title: "Fake Generated Title", needsRefinement: false } };
  },
};
