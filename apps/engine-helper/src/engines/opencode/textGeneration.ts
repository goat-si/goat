// OpenCode 1.x one-shot structured text generation, ported from GOAT v1
// packages/provider-opencode/src/server/textGeneration.ts at 916b5ccc1b2.
import type { EngineHost } from "../../engine.ts";
import { HelperError, type GenerateTextParams, type GenerateTextResult } from "../../protocol.ts";
import { createDeadlineSignal, parseJsonReply, withTempDir } from "../../textGeneration.ts";
import { client, sdk, startServer, verifyServerVersion } from "./runtime.ts";

function parseModelSlug(slug: string): { providerID: string; modelID: string } | null {
  const trimmed = slug.trim();
  const slash = trimmed.indexOf("/");
  if (slash <= 0 || slash === trimmed.length - 1) return null;
  return { providerID: trimmed.slice(0, slash), modelID: trimmed.slice(slash + 1) };
}

interface PromptFailure {
  readonly name?: string;
  readonly statusCode?: number;
}

function getPromptFailure(error: unknown): PromptFailure | null {
  if (!error || typeof error !== "object") return null;
  const record = error as Record<string, unknown>;
  const name = typeof record.name === "string" && record.name.trim().length > 0 ? record.name.trim() : undefined;
  const data = record.data && typeof record.data === "object" ? (record.data as Record<string, unknown>) : {};
  const statusCode =
    typeof data.statusCode === "number" && Number.isInteger(data.statusCode) ? data.statusCode : undefined;
  const hasMessage = typeof data.message === "string" && data.message.trim().length > 0;
  if (!name && statusCode === undefined && !hasMessage) return null;
  return {
    ...(name !== undefined ? { name } : {}),
    ...(statusCode !== undefined ? { statusCode } : {}),
  };
}

function classifyPromptFailure(failure: PromptFailure): HelperError {
  if (failure.name === "ProviderAuthError" || failure.statusCode === 401 || failure.statusCode === 403) {
    return new HelperError(
      "refused",
      "The model provider rejected the credentials. Check the provider's sign-in or API key in OpenCode.",
    );
  }
  if (failure.statusCode === 429) {
    return new HelperError("refused", "The model provider's usage or rate limit was reached. Try again later.");
  }
  if (failure.name === "ContextOverflowError") {
    return new HelperError("transport", "The prompt is too long for the selected model's context window.");
  }
  if (failure.name === "MessageAbortedError") {
    return new HelperError("transport", "OpenCode stopped the generation.");
  }
  if (failure.statusCode !== undefined) {
    return new HelperError("transport", `The model provider failed the request (HTTP ${failure.statusCode}).`);
  }
  return new HelperError("transport", "OpenCode could not generate the text.");
}

function extractTextParts(parts: ReadonlyArray<unknown> | undefined): string {
  const texts: string[] = [];
  for (const part of parts ?? []) {
    if (
      part !== null &&
      typeof part === "object" &&
      "type" in part &&
      (part as { type?: unknown }).type === "text" &&
      "text" in part &&
      typeof (part as { text?: unknown }).text === "string"
    ) {
      texts.push((part as { text: string }).text);
    }
  }
  return texts.join("").trim();
}

export async function generateOpenCode1Text(
  params: GenerateTextParams,
  _host: EngineHost,
  parentSignal: AbortSignal,
): Promise<GenerateTextResult> {
  const parsedModel = parseModelSlug(params.model);
  if (!parsedModel) {
    throw new HelperError("bad_request", "OpenCode model selection must use the 'provider/model' format.");
  }

  const deadline = createDeadlineSignal(params.timeoutMs, parentSignal);
  try {
    return await withTempDir("goat2-opencode-text-", async (tempCwd) => {
      const module = await sdk();
      const server = await startServer(module, tempCwd, params.launch);
      let sessionId: string | undefined;
      let serverExited = false;
      const serverExit = new Promise<never>((_, reject) => {
        server.onExit(() => {
          serverExited = true;
          reject(new HelperError("transport", "OpenCode server exited unexpectedly."));
        });
      });
      // Prevent unhandled rejection if the prompt finishes before serverExit.
      void serverExit.catch(() => {});

      const api = client(module, server, tempCwd);
      try {
        await verifyServerVersion(api);
        if (deadline.signal.aborted) {
          throw new HelperError(
            "transport",
            deadline.timedOut() ? "OpenCode text generation timed out." : "OpenCode text generation was cancelled.",
          );
        }

        const session = await api.session.create(
          {
            title: "GOAT text generation",
            permission: [{ permission: "*", pattern: "*", action: "deny" }],
          },
          { signal: deadline.signal },
        );
        if (!session.data?.id) {
          throw new HelperError("transport", "OpenCode session.create returned no session payload.");
        }
        sessionId = session.data.id;

        const variant = params.reasoningEffort?.trim();
        const promptPromise = api.session.prompt(
          {
            sessionID: sessionId,
            model: parsedModel,
            tools: { "*": false },
            ...(variant && variant !== "goat:default" ? { variant } : {}),
            parts: [{ type: "text", text: params.prompt }],
          },
          { signal: deadline.signal },
        );

        const aborted = new Promise<never>((_, reject) => {
          const onAbort = () => {
            reject(
              new HelperError(
                "transport",
                deadline.timedOut()
                  ? "OpenCode text generation timed out."
                  : "OpenCode text generation was cancelled.",
              ),
            );
          };
          if (deadline.signal.aborted) {
            onAbort();
            return;
          }
          deadline.signal.addEventListener("abort", onAbort, { once: true });
        });
        void aborted.catch(() => {});

        let result: Awaited<typeof promptPromise>;
        try {
          result = await Promise.race([promptPromise, serverExit, aborted]);
        } catch (error) {
          if (sessionId && !serverExited) {
            await api.session
              .abort({ sessionID: sessionId }, { signal: AbortSignal.timeout(5_000) })
              .catch(() => {});
          }
          throw error;
        }

        const parts = result.data?.parts ?? [];
        if (parts.some((part) => (part as { type?: unknown })?.type === "tool")) {
          throw new HelperError("transport", "OpenCode attempted a tool during text generation.");
        }
        const promptFailure = getPromptFailure(result.data?.info?.error);
        if (promptFailure) {
          throw classifyPromptFailure(promptFailure);
        }
        const rawText = extractTextParts(parts);
        if (!rawText) {
          throw new HelperError("transport", "OpenCode returned empty output.");
        }
        return { value: parseJsonReply(rawText, "OpenCode") };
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
        if (sessionId && !serverExited) {
          await api.session
            .delete({ sessionID: sessionId }, { signal: AbortSignal.timeout(5_000) })
            .catch(() => {});
        }
        await server.close().catch(() => {});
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
