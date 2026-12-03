import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import type * as SchemaAST from "effect/SchemaAST";

import {
  validateMemoryGenerationResult,
  GenerateMemorySummaryOutcome,
  GenerateMemorySummaryResult,
  ResolveMemoryConflictExecutionResult,
  type ChatAttachment,
  type ModelSelection,
  TextGenerationError,
} from "@goat/contracts";
import { formatGeneratedBranchName, sanitizeFeatureBranchName } from "@goat/shared/git";
import { extractJsonObject } from "@goat/shared/schemaJson";

import {
  buildChannelReceptionPrompt,
  ChannelReceptionModelOutput,
  toChannelReceptionResult,
} from "./channelReceptionPrompt.ts";
import {
  buildMemoryConflictPrompt,
  buildMemorySummaryPrompt,
  isNoDurableMemoryText,
  memoryEvidenceSources,
  memoryResultFromModelOutput,
  MemoryPromotingModelAnswer,
  type MemorySummaryModelOutput,
} from "./memoryGenerationPrompts.ts";
import { noMemoryGeneration, type MemoryRunner } from "./memoryGenerationRunner.ts";
export type { MemoryRunner } from "./memoryGenerationRunner.ts";
import type { ProviderTextGeneration, TextGenerationOperations } from "./textGeneration.ts";
import {
  buildBranchNamePrompt,
  buildCommitMessagePrompt,
  buildPrContentPrompt,
  buildReviewGuidePrompt,
  buildSpeechPostProcessingPrompt,
  buildThreadTitlePrompt,
} from "./textGenerationPrompts.ts";
import {
  sanitizeCommitSubject,
  sanitizePrTitle,
  sanitizeThreadTitle,
} from "./textGenerationUtils.ts";

export type Operation = keyof TextGenerationOperations;
export const isMemoryOperation = (
  operation: Operation,
): operation is "resolveMemoryConflict" | "generateMemorySummary" =>
  operation === "resolveMemoryConflict" || operation === "generateMemorySummary";

/**
 * Parse options for a provider's raw structured output. Memory output is authority-bearing, so a
 * key outside its schema fails the decode instead of being silently dropped.
 */
export const outputDecodeOptions = (operation: Operation): SchemaAST.ParseOptions | undefined =>
  isMemoryOperation(operation) ? { onExcessProperty: "error" } : undefined;
const sameMemorySelection = (
  a: import("@goat/contracts").MemoryModelSelection,
  b: import("@goat/contracts").MemoryModelSelection,
) =>
  a.instanceId === b.instanceId &&
  a.model === b.model &&
  (a.options?.length ?? 0) === (b.options?.length ?? 0) &&
  (a.options ?? []).every(
    (option, i) => option.id === b.options?.[i]?.id && option.value === b.options[i]?.value,
  );
const decodeMemorySummaryExecution = Schema.decodeUnknownEffect(GenerateMemorySummaryOutcome);
const decodePromotionCandidate = Schema.decodeUnknownOption(GenerateMemorySummaryResult);
const decodePromotingAnswer = Schema.decodeUnknownOption(MemoryPromotingModelAnswer);
const decodeMemoryConflictExecution = Schema.decodeUnknownEffect(
  ResolveMemoryConflictExecutionResult,
);

export interface Request<S extends Schema.Top, Prompt = string> {
  readonly operation: Operation;
  readonly cwd: string;
  readonly prompt: Prompt;
  readonly outputSchema: S;
  readonly modelSelection: ModelSelection;
  readonly attachments?: ReadonlyArray<ChatAttachment> | undefined;
  /** Investigate cwd with read-only tools across turns; fail if the runner cannot guarantee read-only access. */
  readonly investigate?:
    | {
        readonly timeoutMs: number;
        /** cwd holds the content under review; paths the user configured resolve here instead. */
        readonly projectCwd: string;
      }
    | undefined;
}

const INVESTIGATION_TIMEOUT_MS = 15 * 60_000;

export const investigationUnsupported = (operation: Operation, provider: string) =>
  new TextGenerationError({
    operation,
    detail: `${provider} cannot investigate a checkout read-only. Choose another review guide model, or source control writer model when none is set.`,
  });

export type Runner<Prompt = string> = <S extends Schema.Top>(
  request: Request<S, Prompt>,
) => Effect.Effect<S["Type"], TextGenerationError, S["DecodingServices"]>;

export const withoutInvestigation =
  (provider: string, run: Runner): Runner =>
  (request) =>
    request.investigate
      ? Effect.fail(investigationUnsupported(request.operation, provider))
      : run(request);

export const decodeJsonReply = <S extends Schema.Top>(
  request: Pick<Request<S>, "operation" | "outputSchema">,
  provider: string,
  text: string,
) => {
  const decodeOutput = Schema.decodeEffect(Schema.fromJsonString(request.outputSchema));
  return decodeOutput(extractJsonObject(text), outputDecodeOptions(request.operation)).pipe(
    Effect.mapError(
      (cause) =>
        new TextGenerationError({
          operation: request.operation,
          detail: `${provider} returned invalid structured output.`,
          cause,
        }),
    ),
  );
};

export const generatedThreadTitle = (raw: string) => {
  const title = sanitizeThreadTitle(raw);
  return title.toLowerCase() === "title"
    ? Effect.fail(
        new TextGenerationError({
          operation: "generateThreadTitle",
          detail: 'The model returned the placeholder title "title".',
        }),
      )
    : Effect.succeed(title);
};

export interface FromRunnerOptions {
  readonly memory:
    | false
    | {
        readonly capabilities: ProviderTextGeneration["memoryCapabilities"];
        readonly run: MemoryRunner;
      };
  /**
   * Also offer channel reception. Only providers whose runner has been checked to run it with
   * tools off and in an empty directory turn this on.
   */
  readonly channelReception?: Runner<Effect.Effect<string>>;
}

function memoryOperations(name: string, runMemory: MemoryRunner) {
  const resolveMemoryConflict: NonNullable<ProviderTextGeneration["resolveMemoryConflict"]> =
    Effect.fn(`${name}.resolveMemoryConflict`)(function* (input) {
      const request = yield* buildMemoryConflictPrompt(input);
      const generated = yield* runMemory({
        operation: "resolveMemoryConflict",
        cwd: input.cwd,
        modelSelection: input.modelSelection,
        ...request,
      });
      const result = yield* decodeMemoryConflictExecution(
        {
          ...generated,
          result: memoryResultFromModelOutput(generated.result, memoryEvidenceSources(input)),
        },
        { onExcessProperty: "error" },
      ).pipe(
        Effect.mapError(
          (cause) =>
            new TextGenerationError({
              operation: "resolveMemoryConflict",
              detail: "Memory result is invalid.",
              cause,
            }),
        ),
      );
      if (
        !validateMemoryGenerationResult(input, result.result) ||
        result.execution.providerInstanceId !== input.modelSelection.instanceId ||
        !sameMemorySelection(result.execution.requestedModelSelection, input.modelSelection)
      )
        return yield* new TextGenerationError({
          operation: "resolveMemoryConflict",
          detail: "Memory evidence or execution is invalid.",
        });
      return result;
    });
  const generateMemorySummary: NonNullable<ProviderTextGeneration["generateMemorySummary"]> =
    Effect.fn(`${name}.generateMemorySummary`)(function* (input) {
      const request = yield* buildMemorySummaryPrompt(input);
      const generated = yield* runMemory({
        operation: "generateMemorySummary",
        cwd: input.cwd,
        modelSelection: input.modelSelection,
        ...request,
      });
      const answer = generated.result;
      const sources = memoryEvidenceSources(input);
      const candidate = (output: MemorySummaryModelOutput | null) =>
        output === null || isNoDurableMemoryText(output.text)
          ? null
          : memoryResultFromModelOutput(output, sources);
      // A promotion is optional: one that fails validation or rests only on model evidence is
      // dropped without failing the summary it came with.
      const promotion = (output: MemorySummaryModelOutput | null) => {
        const decoded = decodePromotionCandidate(candidate(output), { onExcessProperty: "error" });
        return Option.isSome(decoded) &&
          decoded.value.evidence.some((evidence) => evidence.origin !== "model") &&
          validateMemoryGenerationResult(input, decoded.value)
          ? decoded.value
          : null;
      };
      const promoting = input.promote ? decodePromotingAnswer(answer) : Option.none();
      const result = yield* decodeMemorySummaryExecution(
        {
          execution: generated.execution,
          result: candidate(answer.summary),
          ...(Option.isSome(promoting)
            ? {
                promotions: {
                  project: promotion(promoting.value.project),
                  user: promotion(promoting.value.user),
                },
              }
            : {}),
        },
        { onExcessProperty: "error" },
      ).pipe(
        Effect.mapError(
          (cause) =>
            new TextGenerationError({
              operation: "generateMemorySummary",
              detail: "Memory result is invalid.",
              cause,
            }),
        ),
      );
      if (
        (result.result !== null && !validateMemoryGenerationResult(input, result.result)) ||
        result.execution.providerInstanceId !== input.modelSelection.instanceId ||
        !sameMemorySelection(result.execution.requestedModelSelection, input.modelSelection)
      )
        return yield* new TextGenerationError({
          operation: "generateMemorySummary",
          detail: "Memory evidence or execution is invalid.",
        });
      return result;
    });
  return { resolveMemoryConflict, generateMemorySummary };
}

export function fromRunner(
  name: string,
  run: Runner,
  options: FromRunnerOptions = { memory: false },
): ProviderTextGeneration {
  const generateCommitMessage: ProviderTextGeneration["generateCommitMessage"] = Effect.fn(
    `${name}.generateCommitMessage`,
  )(function* (input) {
    const generated = yield* run({
      operation: "generateCommitMessage",
      cwd: input.cwd,
      modelSelection: input.modelSelection,
      ...buildCommitMessagePrompt({
        branch: input.branch,
        stagedSummary: input.stagedSummary,
        stagedPatch: input.stagedPatch,
        includeBranch: input.includeBranch === true,
        policy: input.policy,
      }),
    });
    return {
      subject: sanitizeCommitSubject(generated.subject),
      body: generated.body.trim(),
      ...("branch" in generated && typeof generated.branch === "string"
        ? { branch: sanitizeFeatureBranchName(generated.branch) }
        : {}),
    };
  });

  const generatePrContent: ProviderTextGeneration["generatePrContent"] = Effect.fn(
    `${name}.generatePrContent`,
  )(function* (input) {
    const generated = yield* run({
      operation: "generatePrContent",
      cwd: input.cwd,
      modelSelection: input.modelSelection,
      ...buildPrContentPrompt({
        baseBranch: input.baseBranch,
        headBranch: input.headBranch,
        commitSummary: input.commitSummary,
        diffSummary: input.diffSummary,
        diffPatch: input.diffPatch,
        policy: input.policy,
        changeRequestTemplate: input.changeRequestTemplate,
        threadContext: input.threadContext,
      }),
    });
    return { title: sanitizePrTitle(generated.title), body: generated.body.trim() };
  });

  const generateBranchName: ProviderTextGeneration["generateBranchName"] = Effect.fn(
    `${name}.generateBranchName`,
  )(function* (input) {
    const generated = yield* run({
      operation: "generateBranchName",
      cwd: input.cwd,
      modelSelection: input.modelSelection,
      attachments: input.attachments,
      ...buildBranchNamePrompt({
        message: input.message,
        attachments: input.attachments,
        naming: input.naming,
      }),
    });
    return { branch: formatGeneratedBranchName(generated.branch, input.naming) };
  });

  const generateThreadTitle: ProviderTextGeneration["generateThreadTitle"] = Effect.fn(
    `${name}.generateThreadTitle`,
  )(function* (input) {
    const generated = yield* run({
      operation: "generateThreadTitle",
      cwd: input.cwd,
      modelSelection: input.modelSelection,
      attachments: input.attachments,
      ...buildThreadTitlePrompt({
        message: input.message,
        projectTitle: input.projectTitle,
        previousTitle: input.previousTitle,
        forkSource: input.forkSource,
        linkedContext: input.linkedContext,
        attachments: input.attachments,
        instructions: input.instructions,
      }),
    });
    return {
      title: yield* generatedThreadTitle(generated.title),
      ...(generated.needsRefinement ? { needsRefinement: true } : {}),
    };
  });

  const runReception = options.channelReception;
  const generateChannelReception: ProviderTextGeneration["generateChannelReception"] =
    runReception &&
    Effect.fn(`${name}.generateChannelReception`)(function* (input) {
      // Each attempt renders the prompt when the provider is ready to consume stdin.
      const prompt = Effect.suspend(() =>
        input.recheckInput ? input.recheckInput(input.input) : Effect.succeed(input.input),
      ).pipe(Effect.map((authorized) => buildChannelReceptionPrompt(authorized).prompt));
      const generated = yield* runReception({
        operation: "generateChannelReception",
        cwd: input.cwd,
        modelSelection: input.modelSelection,
        prompt,
        outputSchema: ChannelReceptionModelOutput,
      });
      const result = toChannelReceptionResult(generated);
      if (Option.isNone(result)) {
        return yield* new TextGenerationError({
          operation: "generateChannelReception",
          detail: "The model chose an action without the fields it needs.",
        });
      }
      return result.value;
    });

  const generateReviewGuide: ProviderTextGeneration["generateReviewGuide"] = Effect.fn(
    `${name}.generateReviewGuide`,
  )(function* (input) {
    return yield* run({
      operation: "generateReviewGuide",
      cwd: input.cwd,
      modelSelection: input.modelSelection,
      investigate: { timeoutMs: INVESTIGATION_TIMEOUT_MS, projectCwd: input.projectCwd },
      ...buildReviewGuidePrompt(input),
    });
  });

  const generateSpeechPostProcessing: NonNullable<
    ProviderTextGeneration["generateSpeechPostProcessing"]
  > = Effect.fn(`${name}.generateSpeechPostProcessing`)(function* (input) {
    const generated = yield* run({
      operation: "generateSpeechPostProcessing",
      cwd: input.cwd,
      modelSelection: input.modelSelection,
      ...buildSpeechPostProcessingPrompt({
        transcript: input.transcript,
        draftText: input.draftText,
        instructions: input.instructions,
        language: input.language,
      }),
    });
    return { text: generated.text.trim() };
  });

  return {
    ...(options.memory === false
      ? noMemoryGeneration
      : {
          memoryCapabilities: options.memory.capabilities,
          ...memoryOperations(name, options.memory.run),
        }),
    generateCommitMessage,
    generatePrContent,
    generateBranchName,
    generateThreadTitle,
    ...(generateChannelReception ? { generateChannelReception } : {}),
    generateReviewGuide,
    generateSpeechPostProcessing,
  } satisfies ProviderTextGeneration;
}
