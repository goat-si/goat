// OpenCode 2 one-shot structured text generation, ported from GOAT v1
// packages/provider-opencode/src/server/v2/textGeneration.ts at 916b5ccc1b2.
import { randomUUID } from "node:crypto";
import type { V2Event } from "@opencode/client";
import type { EngineHost } from "../../engine.ts";
import { failureCategory, safeFailure } from "../../failures.ts";
import { HelperError, type GenerateTextParams, type GenerateTextResult } from "../../protocol.ts";
import { createDeadlineSignal, parseJsonReply, withTempDir } from "../../textGeneration.ts";
import { modelRef } from "./modelRef.ts";
import { startOpenCode2Runtime, type OpenCode2Runtime } from "./runtime.ts";

// Free models refuse denied read/shell permissions; ask and reject requests as they arrive (v1 v2/textGeneration.ts:39-40).
const GENERATION_PERMISSIONS = [{ action: "*", resource: "*", effect: "ask" as const }];

function resolveModelRef(params: GenerateTextParams) {
  const variant = params.reasoningEffort?.trim();
  const ref = modelRef(
    {
      instanceId: params.instanceId ?? "opencode",
      model: params.model,
      options: variant ? [{ id: "variant", value: variant }] : null,
    },
    undefined,
  );
  if (!ref) {
    throw new HelperError("bad_request", "OpenCode model selection must use the 'provider/model' format.");
  }
  return ref;
}

// Classify OpenCode 2 failure payloads via shared failure rules without echoing raw error text
// (matching engines/opencode2/session.ts:625-635).
function classifyOpenCode2Failure(error: unknown, fallbackMessage: string): HelperError {
  if (error instanceof HelperError) return error;
  const record = error !== null && typeof error === "object" ? (error as Record<string, unknown>) : undefined;
  const response =
    record?.response !== null && typeof record?.response === "object"
      ? (record.response as Record<string, unknown>)
      : undefined;
  const text = [record?.message, response?.body].filter((part): part is string => typeof part === "string").join("\n");
  const category = failureCategory({
    status: record?.status ?? record?.statusCode,
    type: record?.type,
    name: record?.name,
    code: record?.code,
    text,
  });
  if (category !== undefined) {
    const failure = safeFailure("OpenCode", category);
    return new HelperError(failure.auth || failure.kind === "usage_limit" ? "refused" : "transport", failure.message);
  }
  return new HelperError("transport", fallbackMessage);
}

function eventSessionId(event: V2Event): string | undefined {
  const data = (event as { data?: unknown }).data;
  if (typeof data !== "object" || data === null) return undefined;
  if ("sessionID" in data && typeof (data as { sessionID?: unknown }).sessionID === "string") {
    return (data as { sessionID: string }).sessionID;
  }
  if (
    "form" in data &&
    typeof (data as { form?: unknown }).form === "object" &&
    (data as { form?: { sessionID?: unknown } }).form !== null &&
    typeof (data as { form: { sessionID?: unknown } }).form.sessionID === "string"
  ) {
    return (data as { form: { sessionID: string } }).form.sessionID;
  }
  return undefined;
}

export async function generateOpenCode2TextWithRuntime(
  runtime: OpenCode2Runtime,
  params: GenerateTextParams,
  tempCwd: string,
  parentSignal: AbortSignal,
): Promise<GenerateTextResult> {
  let ref: ReturnType<typeof resolveModelRef>;
  try {
    ref = resolveModelRef(params);
  } catch (error) {
    await runtime.close().catch(() => {});
    throw error;
  }

  const deadline = createDeadlineSignal(params.timeoutMs, parentSignal);
  let sessionId: string | undefined;
  const { client } = runtime;

  type Outcome =
    | { readonly kind: "text"; readonly text: string }
    | { readonly kind: "error"; readonly error: HelperError };
  const outcome = Promise.withResolvers<Outcome>();
  const texts = new Map<string, string>();
  let settled = false;
  const finish = (value: Outcome) => {
    if (settled) return;
    settled = true;
    outcome.resolve(value);
  };

  const onAbort = () => {
    finish({
      kind: "error",
      error: new HelperError(
        "transport",
        deadline.timedOut() ? "OpenCode text generation timed out." : "OpenCode text generation was cancelled.",
      ),
    });
  };
  if (deadline.signal.aborted) {
    onAbort();
  } else {
    deadline.signal.addEventListener("abort", onAbort, { once: true });
  }

  void runtime.failure.then((err) => {
    if (err) {
      finish({ kind: "error", error: new HelperError("transport", "OpenCode server exited unexpectedly.") });
    }
  });

  // Consume runtime.events (subscribed before runtime start resolved).
  const eventLoop = (async () => {
    try {
      for await (const event of runtime.events) {
        if (settled) break;
        if (sessionId === undefined || eventSessionId(event) !== sessionId) continue;

        if (event.type === "session.text.ended") {
          const data = event.data as { assistantMessageID?: string; ordinal?: number; text?: string };
          if (typeof data.text === "string") {
            texts.set(`${data.assistantMessageID ?? ""}:${data.ordinal ?? texts.size}`, data.text);
          }
          continue;
        }
        if (event.type === "permission.asked") {
          const data = event.data as { sessionID: string; id: string };
          await client.permission
            .reply(
              {
                sessionID: data.sessionID,
                requestID: data.id,
                decision: "reject",
                message: "Tools are not available while generating text.",
              },
              { signal: AbortSignal.timeout(5_000) },
            )
            .catch(() => {});
          continue;
        }
        if (event.type === "form.created") {
          const data = event.data as { form?: { id?: string; sessionID?: string } };
          if (data.form?.id && data.form.sessionID) {
            await client.session.form
              .cancel(
                { sessionID: data.form.sessionID, formID: data.form.id },
                { signal: AbortSignal.timeout(5_000) },
              )
              .catch(() => {});
          }
          finish({
            kind: "error",
            error: new HelperError("transport", "OpenCode requested interactive input during text generation."),
          });
          break;
        }
        if (event.type === "session.execution.succeeded") {
          finish({ kind: "text", text: [...texts.values()].join("\n").trim() });
          break;
        }
        if (event.type === "session.execution.failed") {
          const data = event.data as { error?: unknown };
          finish({
            kind: "error",
            error: classifyOpenCode2Failure(data.error, "OpenCode could not generate the text."),
          });
          break;
        }
        if (event.type === "session.execution.interrupted") {
          finish({ kind: "error", error: new HelperError("transport", "OpenCode stopped the generation.") });
          break;
        }
      }
      if (!settled) {
        finish({ kind: "error", error: new HelperError("transport", "The OpenCode event stream was lost.") });
      }
    } catch {
      finish({ kind: "error", error: new HelperError("transport", "The OpenCode event stream was lost.") });
    }
  })();

  try {
    if (deadline.signal.aborted) {
      throw new HelperError(
        "transport",
        deadline.timedOut() ? "OpenCode text generation timed out." : "OpenCode text generation was cancelled.",
      );
    }

    const session = await client.session.create(
      {
        title: "GOAT text generation",
        location: { directory: tempCwd },
        model: ref,
        permissions: GENERATION_PERMISSIONS,
      },
      { signal: deadline.signal },
    );
    sessionId = session.id;

    const promptPromise = client.session.prompt(
      {
        id: `msg_${randomUUID()}`,
        sessionID: sessionId,
        text: params.prompt,
      },
      { signal: deadline.signal },
    );
    await Promise.race([
      promptPromise.then(
        () => undefined,
        (cause) => {
          if (!settled) {
            finish({
              kind: "error",
              error: classifyOpenCode2Failure(cause, "OpenCode prompt failed."),
            });
          }
        },
      ),
      outcome.promise.then(() => undefined),
    ]);

    const result = await outcome.promise;
    if (result.kind === "error") {
      if (sessionId && deadline.signal.aborted) {
        await client.session
          .interrupt({ sessionID: sessionId }, { signal: AbortSignal.timeout(5_000) })
          .catch(() => {});
      }
      throw result.error;
    }
    if (!result.text) {
      throw new HelperError("transport", "OpenCode returned empty output.");
    }
    return { value: parseJsonReply(result.text, "OpenCode") };
  } catch (error) {
    if (error instanceof HelperError) throw error;
    if (deadline.signal.aborted) {
      throw new HelperError(
        "transport",
        deadline.timedOut() ? "OpenCode text generation timed out." : "OpenCode text generation was cancelled.",
      );
    }
    throw new HelperError("transport", "OpenCode text generation failed.");
  } finally {
    deadline.dispose();
    if (sessionId) {
      await client.session
        .interrupt({ sessionID: sessionId }, { signal: AbortSignal.timeout(5_000) })
        .catch(() => {});
      const sessionApi = client.session as typeof client.session & {
        remove?: (i: { sessionID: string }, o?: { signal?: AbortSignal }) => Promise<void>;
      };
      if (typeof sessionApi.remove === "function") {
        try {
          await sessionApi.remove({ sessionID: sessionId }, { signal: AbortSignal.timeout(5_000) });
        } catch {}
      }
    }
    await runtime.close().catch(() => {});
    await eventLoop.catch(() => {});
  }
}

export async function generateOpenCode2Text(
  params: GenerateTextParams,
  _host: EngineHost,
  parentSignal: AbortSignal,
): Promise<GenerateTextResult> {
  // Validate before launching an OpenCode 2 server so invalid model slugs never start or leak one.
  resolveModelRef(params);
  const deadline = createDeadlineSignal(params.timeoutMs, parentSignal);
  try {
    return await withTempDir("goat2-opencode2-text-", async (tempCwd) => {
      const runtime = await startOpenCode2Runtime({
        cwd: tempCwd,
        launch: params.launch,
        ...(params.serverUrl !== undefined ? { serverUrl: params.serverUrl } : {}),
        ...(params.serverPassword !== undefined ? { serverPassword: params.serverPassword } : {}),
        signal: deadline.signal,
        startupTimeoutMs: Math.min(15_000, Math.max(1_000, params.timeoutMs)),
      });
      try {
        return await generateOpenCode2TextWithRuntime(runtime, params, tempCwd, deadline.signal);
      } finally {
        await runtime.close().catch(() => {});
      }
    });
  } catch (error) {
    if (error instanceof HelperError) throw error;
    if (deadline.signal.aborted) {
      throw new HelperError(
        "transport",
        deadline.timedOut() ? "OpenCode text generation timed out." : "OpenCode text generation was cancelled.",
      );
    }
    throw new HelperError("transport", "OpenCode text generation failed.");
  } finally {
    deadline.dispose();
  }
}
