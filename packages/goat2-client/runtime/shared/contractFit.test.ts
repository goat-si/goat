// Zone A may not import @goat2/contracts, so src/shared names the few contract fields it reads. The contract types still
// fit them: a contract change that breaks one fails this file's typecheck.
import { expectTypeOf, it } from "vitest";
import type {
  OrchestrationV2Subagent,
  PreviewAutomationResizeInput,
  PreviewViewportPresetId as ContractPreviewViewportPresetId,
  PreviewViewportSetting,
  PullRequestChangeBreakdown,
  ServerProviderSkill,
  TerminalSummary,
  ThreadLinkedPullRequest,
  ThreadPullRequestLink,
} from "@goat2/contracts";
import type { summarizeChangedFiles } from "@goat2/client/changed-file-kind";
import type { matchInlineSkills } from "@goat2/client/inline-skills";
import type { SubagentStatus } from "@goat2/client/orchestration-timing";
import type { PreviewViewportPresetId, resolvePreviewViewport } from "@goat2/client/preview-viewport";
import type { resolveTerminalSessionLabel } from "@goat2/client/terminal-labels";
import type { LinkedPullRequestFields, ThreadPullRequestLinkFields } from "@goat2/client/thread-pull-requests";

it("contract types fit the fields @goat2/client reads", () => {
  expectTypeOf<ThreadPullRequestLink>().toExtend<ThreadPullRequestLinkFields>();
  expectTypeOf<ThreadLinkedPullRequest>().toExtend<LinkedPullRequestFields>();
  expectTypeOf<ServerProviderSkill>().toExtend<Parameters<typeof matchInlineSkills>[1][number]>();
  expectTypeOf<NonNullable<PullRequestChangeBreakdown>>().toExtend<ReturnType<typeof summarizeChangedFiles>>();
  expectTypeOf<ReturnType<typeof summarizeChangedFiles>>().toExtend<NonNullable<PullRequestChangeBreakdown>>();
  expectTypeOf<TerminalSummary>().toExtend<NonNullable<Parameters<typeof resolveTerminalSessionLabel>[1]>>();
  expectTypeOf<SubagentStatus>().toEqualTypeOf<OrchestrationV2Subagent["status"]>();
  expectTypeOf<PreviewViewportPresetId>().toEqualTypeOf<ContractPreviewViewportPresetId>();
  expectTypeOf<PreviewAutomationResizeInput>().toExtend<Parameters<typeof resolvePreviewViewport>[0]>();
  expectTypeOf<ReturnType<typeof resolvePreviewViewport>>().toExtend<PreviewViewportSetting>();
});
