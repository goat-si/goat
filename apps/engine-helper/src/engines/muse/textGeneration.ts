// Muse one-shot structured text generation, ported from GOAT v1
// packages/provider-muse/src/server/textGeneration.ts at 916b5ccc1b2.
import type { EngineHost } from "../../engine.ts";
import { HelperError, type GenerateTextParams, type GenerateTextResult } from "../../protocol.ts";
import { createDeadlineSignal, parseJsonReply, withTempDir } from "../../textGeneration.ts";
import { createMuseHost } from "./sdk.ts";

const MUSE_DEFAULT_MODEL = "default";
const DEFAULT_REASONING_EFFORT = "low";

type Native = Record<string, any>;

function isUsageLimitMessage(message: string | undefined): boolean {
  if (!message) return false;
  return /quota|usage.?limit|rate.?limit/i.test(message);
}

function classifyTurnFailure(error: { kind?: string; message?: string; quota?: unknown } | undefined): HelperError {
  if (error?.quota !== undefined || isUsageLimitMessage(error?.message)) {
    return new HelperError("refused", "Muse Code usage limit reached. Try again after it resets.");
  }
  if (error?.kind === "authRequired" || /auth|login|sign.?in|unauthor/i.test(error?.message ?? "")) {
    return new HelperError("refused", "Muse Code is not signed in. Run `muse login` on this GOAT host.");
  }
  if (error?.kind === "modelError") {
    return new HelperError("transport", "Muse Code's model request failed. Try again or choose another Muse model.");
  }
  return new HelperError("transport", "Muse Code text generation failed.");
}

export async function generateMuseText(
  params: GenerateTextParams,
  _host: EngineHost,
  parentSignal: AbortSignal,
): Promise<GenerateTextResult> {
  const deadline = createDeadlineSignal(params.timeoutMs, parentSignal);
  const schemaJson = JSON.stringify(params.outputSchema);
  const promptText = `${params.prompt}\n\nReturn only a JSON object matching this schema, with no markdown fences. Do not use tools or ask questions.\n${schemaJson}`;
  const selectedModel = params.model.trim();
  const modelId = selectedModel && selectedModel !== MUSE_DEFAULT_MODEL ? selectedModel : undefined;
  const reasoningEffort = params.reasoningEffort?.trim() || DEFAULT_REASONING_EFFORT;
  const env = { ...process.env, ...params.launch?.env };

  try {
    return await withTempDir("goat2-muse-text-", async (tempCwd) => {
      if (deadline.signal.aborted) {
        throw new HelperError(
          "transport",
          deadline.timedOut() ? "Muse request timed out." : "Muse request was cancelled.",
        );
      }

      const native = await createMuseHost({
        binary: params.launch?.binary || "muse",
        ...(params.launch?.args ? { args: params.launch.args } : {}),
        cwd: tempCwd,
        env,
        readOnly: true,
        // Muse derives SDK turn events from its session log, including completion (v1 textGeneration.ts:289-290).
        sessionLogging: true,
        timeoutMs: Math.min(20_000, Math.max(1_000, params.timeoutMs)),
      });

      const { connection } = native.host;
      let sessionId: string | undefined;
      const turnId = connection.mintCommandId();
      const messages = new Map<string, Native>();
      let settled = false;
      const completion = Promise.withResolvers<string>();
      void completion.promise.catch(() => {});

      const resolveText = (text: string) => {
        if (settled) return;
        settled = true;
        completion.resolve(text);
      };
      const rejectWith = (error: HelperError) => {
        if (settled) return;
        settled = true;
        completion.reject(error);
      };

      const rejectInteractive = async (method: string, payload: Native) => {
        if (method === "approval/requested") {
          if (payload.sessionId !== sessionId) return;
          rejectWith(new HelperError("transport", "Muse requested an interactive action during text generation."));
          const choices = Array.isArray(payload.availableChoices) ? payload.availableChoices : [];
          const deny = choices.find((choice: Native) => choice?.decision === "denied");
          if (deny && sessionId) {
            await connection
              .command("approval/decide", {
                sessionId,
                approvalId: payload.approvalId,
                requirementId: payload.currentRequirementId,
                choiceId: deny.choiceId,
              })
              .catch(() => {});
          }
        } else if (method === "userInput/requested") {
          if (payload.sessionId !== sessionId) return;
          rejectWith(new HelperError("transport", "Muse requested an interactive action during text generation."));
          if (sessionId) {
            await connection
              .command("userInput/cancel", {
                sessionId,
                userInputId: payload.userInputId,
                reason: "GOAT text generation cannot request user input.",
              })
              .catch(() => {});
          }
        }
      };

      connection.onNotification(({ method, params: payload }) => {
        const p = (payload ?? {}) as Native;
        if (method === "item/completed" || method === "item/updated") {
          const item = p.item as Native | undefined;
          if (!item || p.sessionId !== sessionId || item.turnId !== turnId || item.kind !== "agentMessage") {
            return;
          }
          const prev = messages.get(item.itemId);
          if (!prev || (typeof item.revision === "number" && item.revision > (prev.revision ?? -1))) {
            messages.set(item.itemId, item);
          }
        } else if (method === "turn/completed") {
          if (p.sessionId !== sessionId || p.turnId !== turnId) return;
          if (p.terminal === "completed") {
            const answer = [...messages.values()].findLast((item) => !item.retracted);
            if (answer?.truncated) {
              rejectWith(new HelperError("transport", "Muse text generation returned a truncated response."));
            } else {
              resolveText(typeof answer?.text === "string" ? answer.text : "");
            }
          } else {
            const errObj =
              p.error && typeof p.error === "object"
                ? (p.error as { kind?: string; message?: string; quota?: unknown })
                : typeof p.reason === "string"
                  ? { message: p.reason }
                  : undefined;
            rejectWith(classifyTurnFailure(errObj));
          }
        } else if (method === "approval/requested" || method === "userInput/requested") {
          void rejectInteractive(method, p);
        } else if (method === "view/gap") {
          rejectWith(new HelperError("transport", "Muse text generation lost part of its response."));
        }
      });

      connection.onProtocolError(() => {
        rejectWith(new HelperError("transport", "Muse protocol error during text generation."));
      });
      connection.onServerRequest(async () => {
        rejectWith(new HelperError("transport", "GOAT text generation cannot approve interactive requests."));
        throw new Error("GOAT text generation cannot approve interactive requests.");
      });
      void connection.closed.then(
        () => rejectWith(new HelperError("transport", "Muse connection closed before text generation completed.")),
        () => rejectWith(new HelperError("transport", "Muse connection closed before text generation completed.")),
      );
      void native.host.exited.then(
        () => rejectWith(new HelperError("transport", "Muse exited before text generation completed.")),
        () => rejectWith(new HelperError("transport", "Muse exited before text generation completed.")),
      );

      const onAbort = () => {
        rejectWith(
          new HelperError("transport", deadline.timedOut() ? "Muse request timed out." : "Muse request was cancelled."),
        );
      };
      if (deadline.signal.aborted) {
        onAbort();
      } else {
        deadline.signal.addEventListener("abort", onAbort, { once: true });
      }

      try {
        const started = (await Promise.race([
          connection.command("session/start", {
            workspaceRoot: tempCwd,
            providerId: "meta",
            ...(modelId ? { modelId } : {}),
            approvalMode: "denyUnmatched",
          }),
          completion.promise,
        ])) as Native;
        const startedSessionId = started?.session?.sessionId;
        if (typeof startedSessionId !== "string" || !startedSessionId) {
          throw new HelperError("transport", "Muse session/start returned no sessionId.");
        }
        sessionId = startedSessionId;

        const acknowledged = connection.command(
          "turn/start",
          {
            sessionId,
            input: [{ type: "text", text: promptText }],
            reasoningEffort,
          },
          { commandId: turnId },
        );
        const rawText = await Promise.race([
          acknowledged.then(
            () => completion.promise,
            (cause) => {
              if (cause instanceof HelperError) throw cause;
              throw new HelperError("transport", "Muse turn/start failed.");
            },
          ),
          completion.promise,
        ]);
        if (!rawText.trim()) {
          throw new HelperError("transport", "Muse returned empty output.");
        }
        return { value: parseJsonReply(rawText, "Muse") };
      } finally {
        deadline.signal.removeEventListener("abort", onAbort);
        await native.close().catch(() => {});
      }
    });
  } catch (error) {
    if (error instanceof HelperError) throw error;
    if (deadline.signal.aborted) {
      throw new HelperError(
        "transport",
        deadline.timedOut() ? "Muse request timed out." : "Muse request was cancelled.",
      );
    }
    const rawMsg = error instanceof Error ? error.message : "";
    if (/auth|login|sign.?in|unauthor/i.test(rawMsg)) {
      throw new HelperError("refused", "Muse Code is not signed in. Run `muse login` on this GOAT host.");
    }
    throw new HelperError("transport", "Muse Code text generation failed.");
  } finally {
    deadline.dispose();
  }
}
