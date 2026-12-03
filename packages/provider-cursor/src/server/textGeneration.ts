import { sdkBackendMatches } from "./cloud/credentials.ts";
import {
  memoryRunnerCapabilities,
  withMemoryExecution,
  type MemoryGenerationRunnerContext,
} from "@goat/provider-core/server/memoryGenerationRunner";
import { ProviderDriverKind } from "@goat/contracts";
import * as Stream from "effect/Stream";
import * as FileSystem from "effect/FileSystem";

import type { AgentOptions, RunResult } from "@cursor/sdk";
import * as Data from "effect/Data";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import { type ProviderSetupError, TextGenerationError } from "@goat/contracts";
import type { CursorSettings } from "../settings.ts";

import * as TextGenerationOperations from "@goat/provider-core/server/textGenerationOperations";
import { MemoryGenerationRunnerError } from "@goat/provider-core/server/memoryGenerationRunner";
import { cursorSdkModelSelection } from "./sdkModel.ts";
import type { CursorAuth } from "./auth.ts";
import type { CatalogModels, CatalogSdkModels } from "./sessionEnvironment.ts";
import * as CursorAgentSdk from "./CursorAgentSdk.ts";
import * as CursorSdk from "./CursorSdk.ts";
import * as HostProcess from "@goat/shared/HostProcess";

const CURSOR_TIMEOUT_MS = 180_000;
const SDK_SANDBOX_UNSUPPORTED =
  "Local SDK sandboxing was requested, but sandboxing is not supported in this environment. Disable local.sandboxOptions.enabled or remove ~/.cursor/sandbox.json to run without sandboxing.";

const isTextGenerationError = Schema.is(TextGenerationError);

function cursorSdkResultDetail(result: RunResult): string {
  switch (result.status) {
    case "cancelled":
      return "Cursor SDK request was cancelled.";
    case "error":
      return CursorAgentSdk.isCursorUsageLimitError(result.error)
        ? "Cursor usage limit reached. Try again later or choose another text-generation provider."
        : "Cursor SDK request finished with an error.";
    case "finished":
      return "Cursor SDK returned empty output.";
  }
}

class CursorSandboxUnavailable extends Data.TaggedError("CursorSandboxUnavailable")<{
  readonly cause: unknown;
}> {}

// Sandboxing fails without cursorsandbox or after a process-wide unsupported result.
function cursorSandboxUnsupported(cause: unknown): boolean {
  const seen = new Set<object>();
  let current = cause;
  while (typeof current === "object" && current !== null && !seen.has(current)) {
    seen.add(current);
    if (current instanceof Error && current.message === SDK_SANDBOX_UNSUPPORTED) {
      return true;
    }
    current = Reflect.get(current, "cause");
  }
  return false;
}

export const makeCursorTextGeneration = Effect.fn("makeCursorTextGeneration")(function* (
  cursorSettings: CursorSettings,
  environment?: NodeJS.ProcessEnv,
  resolveApiKey?: (environment: NodeJS.ProcessEnv) => Effect.Effect<string, ProviderSetupError>,
  withAccess?: CursorAuth["withAccess"],
  memoryRunnerContext?: MemoryGenerationRunnerContext,
  currentEnvironment: Effect.Effect<NodeJS.ProcessEnv> = Effect.succeed(environment ?? process.env),
  getModels?: CatalogModels,
  getSdkModels?: CatalogSdkModels,
) {
  const fs = yield* FileSystem.FileSystem;
  const sdk = yield* CursorSdk.CursorSdk;
  const home = yield* HostProcess.HomeDirectory;
  const customSandbox = fs.exists(`${home}/.cursor/sandbox.json`);
  const resolveCursorApiKey = Effect.fn("CursorTextGeneration.resolveCursorApiKey")(function* (
    operation: TextGenerationOperations.Operation,
    requestEnvironment: NodeJS.ProcessEnv,
  ) {
    if (!cursorSettings.enabled) {
      return yield* new TextGenerationError({
        operation,
        detail: "Cursor is disabled in GOAT settings.",
      });
    }

    const apiKey = resolveApiKey
      ? yield* resolveApiKey(requestEnvironment)
      : requestEnvironment.CURSOR_API_KEY?.trim();
    if (!apiKey) {
      return yield* new TextGenerationError({
        operation,
        detail: "Sign in with Cursor or add CURSOR_API_KEY in provider settings.",
      });
    }

    return apiKey;
  });

  const verifyBackend = (
    operation: TextGenerationOperations.Operation,
    environment: NodeJS.ProcessEnv,
  ) =>
    sdkBackendMatches(environment.CURSOR_BACKEND_URL)
      ? Effect.void
      : Effect.fail(
          new TextGenerationError({
            operation,
            detail:
              "Cursor backend differs from the loaded SDK or current environment. Restart GOAT to use a different Cursor backend.",
          }),
        );

  const sandboxFailure = (operation: TextGenerationOperations.Operation) =>
    new TextGenerationError({
      operation,
      detail: "Cursor memory generation requires its isolated sandbox.",
      cause: new MemoryGenerationRunnerError({ code: "unavailable" }),
    });

  const preflight = Effect.fn("CursorTextGeneration.preflight")(function* (
    operation: TextGenerationOperations.Operation,
    requestEnvironment: NodeJS.ProcessEnv,
  ) {
    const apiKey = yield* resolveCursorApiKey(operation, requestEnvironment);
    yield* verifyBackend(operation, requestEnvironment);
    const transportRefusal =
      sdk.agentTransportRefusal === undefined
        ? undefined
        : yield* sdk.agentTransportRefusal(requestEnvironment);
    if (transportRefusal !== undefined)
      return yield* new TextGenerationError({ operation, detail: transportRefusal });
    // sandbox.json expands writable paths independently of settingSources; the public API cannot override it.
    if (yield* customSandbox)
      return yield* new TextGenerationError({
        operation,
        detail:
          "Cursor text generation cannot enforce workspace isolation with a custom ~/.cursor/sandbox.json. Use another text-generation provider.",
        cause: new MemoryGenerationRunnerError({ code: "unavailable" }),
      });
    if (TextGenerationOperations.isMemoryOperation(operation) && !(yield* sdk.supportsLocalSandbox))
      return yield* sandboxFailure(operation);
    return apiKey;
  });

  // Ignores `cwd`: the agent runs in an empty temp directory, away from the project.
  const runCursorSelected = Effect.fn("CursorTextGeneration.runCursorJson")(
    function* <S extends Schema.Top>(input: TextGenerationOperations.Request<S>) {
      const { operation, prompt, modelSelection } = input;
      const isMemory = TextGenerationOperations.isMemoryOperation(operation);
      // One capture gives the request its key and every backend and transport check.
      const requestEnvironment = { ...(yield* currentEnvironment) };
      const apiKey = yield* preflight(operation, requestEnvironment);
      const { Agent } = yield* Effect.try(sdk.load);
      const cwd = yield* fs.makeTempDirectoryScoped({ prefix: "goat-cursor-text-" });
      const selectedModel = cursorSdkModelSelection(
        modelSelection,
        getModels?.(apiKey, requestEnvironment) ?? [],
        getSdkModels?.(apiKey, requestEnvironment) ?? [],
      );
      // The SDK keeps SQLite handles open after `agent.close()` and only releases
      // them from a store the caller disposes. Its state lives outside `cwd` so the
      // agent's workspace stays empty.
      const stateRoot = yield* fs.makeTempDirectoryScoped({ prefix: "goat-cursor-text-state-" });
      const store = yield* Effect.acquireRelease(
        Effect.tryPromise(() =>
          sdk.loadSqlite().SqliteLocalAgentStore.open({ workspaceRef: cwd, stateRoot }),
        ),
        (store) => Effect.tryPromise(() => store.dispose()).pipe(Effect.ignore({ log: true })),
      );
      const agentOptions = {
        apiKey,
        mode: "agent",
        tools: [],
        model: selectedModel,
        ...(isMemory ? { disallowedTools: ["mcp", "task"], mcpServers: {} } : {}),
        local: {
          cwd,
          store,
          autoReview: false,
          sandboxOptions: { enabled: true },
          settingSources: [],
          // Memory helpers never resume a saved agent or retry through a different tool policy.
          enableAgentRetries: !isMemory,
        },
      } satisfies AgentOptions;
      const createCursorAgent = Effect.fn("CursorTextGeneration.createAgent")(function* (
        sandboxEnabled: boolean,
      ) {
        yield* verifyBackend(operation, requestEnvironment);
        return yield* Effect.tryPromise((signal) =>
          Agent.create(
            sandboxEnabled
              ? agentOptions
              : {
                  ...agentOptions,
                  local: {
                    ...agentOptions.local,
                    sandboxOptions: { enabled: false },
                  },
                },
          ).then((agent) => {
            if (signal.aborted) agent.close();
            return agent;
          }),
        ).pipe(
          Effect.mapError(
            (cause) =>
              new TextGenerationError({
                operation,
                detail: isMemory
                  ? "Cursor could not create an isolated text generation agent."
                  : "Cursor SDK text generation failed.",
                cause,
              }),
          ),
        );
      });

      const runPrompt = Effect.fn("CursorTextGeneration.runPrompt")(function* (
        sandboxEnabled: boolean,
      ) {
        const run = yield* Effect.acquireRelease(
          createCursorAgent(sandboxEnabled),
          (agent) =>
            Effect.tryPromise(() => agent[Symbol.asyncDispose]()).pipe(
              Effect.timeout("5 seconds"),
              Effect.ignore({ log: true }),
            ),
          { interruptible: true },
        ).pipe(
          Effect.flatMap((agent) =>
            Effect.tryPromise((signal) =>
              agent.send(prompt).then((run) => {
                if (signal.aborted) void run.cancel().catch(() => undefined);
                return run;
              }),
            ),
          ),
          Effect.catchIf(
            (cause) => sandboxEnabled && cursorSandboxUnsupported(cause),
            (cause) =>
              sdk.markLocalSandboxUnsupported.pipe(
                Effect.andThen(Effect.fail(new CursorSandboxUnavailable({ cause }))),
              ),
          ),
        );
        yield* Effect.addFinalizer(() =>
          run.status === "running"
            ? Effect.tryPromise(() => run.cancel()).pipe(
                Effect.timeout("5 seconds"),
                Effect.ignore({ log: true }),
              )
            : Effect.void,
        );
        const wait = Effect.tryPromise(() => run.wait());
        if (!isMemory) return yield* wait;
        // tools: [] enforces denial in the SDK. Any observed tool activity invalidates the result,
        // including a successful JSON answer after an unexpected tool or user-input event.
        const noTools = Stream.fromAsyncIterable(
          run.stream(),
          (cause) =>
            new TextGenerationError({
              operation,
              detail: "Cursor memory generation stream failed.",
              cause,
            }),
        ).pipe(
          Stream.runForEach((message) =>
            message.type === "tool_call" ||
            message.type === "request" ||
            message.type === "task" ||
            (message.type === "assistant" &&
              message.message.content.some((block) => block.type === "tool_use"))
              ? Effect.fail(
                  new TextGenerationError({
                    operation,
                    detail: "Cursor memory generation attempted tools or user input.",
                  }),
                )
              : Effect.void,
          ),
        );
        const [result] = yield* Effect.all([wait, noTools], { concurrency: "unbounded" });
        return result;
      }, Effect.scoped);
      // The SDK can check sandbox support at create or send. Retry only before it accepts a run.
      const request = Effect.gen(function* () {
        const promptResult = yield* runPrompt(true).pipe(
          Effect.catchTags({
            CursorSandboxUnavailable: () =>
              isMemory ? Effect.fail(sandboxFailure(operation)) : runPrompt(false),
          }),
        );
        const rawResult = promptResult.result?.trim() ?? "";
        if (promptResult.status !== "finished" || !rawResult) {
          return yield* new TextGenerationError({
            operation,
            detail: cursorSdkResultDetail(promptResult),
            ...(promptResult.error ? { cause: promptResult.error } : {}),
          });
        }
        return yield* TextGenerationOperations.decodeJsonReply(input, "Cursor SDK", rawResult);
      }).pipe(
        Effect.retry({
          times: 1,
          while: (cause) =>
            !isMemory && isTextGenerationError(cause) && Schema.isSchemaError(cause.cause),
        }),
      );
      const result = yield* request.pipe(
        Effect.timeoutOption(CURSOR_TIMEOUT_MS),
        Effect.flatMap(
          Option.match({
            onNone: () =>
              Effect.fail(
                new TextGenerationError({ operation, detail: "Cursor SDK request timed out." }),
              ),
            onSome: (value) => Effect.succeed(value),
          }),
        ),
      );
      return { result, effectiveModel: selectedModel.id };
    },
    (effect, input) => {
      const { operation } = input;
      return effect.pipe(
        Effect.scoped,
        (effect) => (withAccess ? withAccess(effect) : effect),
        Effect.scoped,
        Effect.mapError((cause) =>
          isTextGenerationError(cause)
            ? cause
            : new TextGenerationError({
                operation,
                detail: "Cursor SDK text generation failed.",
                cause,
              }),
        ),
      );
    },
  );

  const generation = TextGenerationOperations.fromRunner(
    "CursorTextGeneration",
    TextGenerationOperations.withoutInvestigation("Cursor", (request) =>
      runCursorSelected(request).pipe(Effect.map((selected) => selected.result)),
    ),
    {
      memory: {
        capabilities: memoryRunnerCapabilities("cursor", memoryRunnerContext, {
          available: currentEnvironment.pipe(
            Effect.flatMap((environment) => preflight("generateMemorySummary", environment)),
            Effect.isSuccess,
          ),
        }),
        run: withMemoryExecution(
          memoryRunnerContext,
          ProviderDriverKind.make("cursor"),
          runCursorSelected,
        ),
      },
    },
  );
  return { ...generation, memoryRevocation: sdk.localSandboxRefusal };
});
