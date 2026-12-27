// Zone A may not import @goat2/contracts, so src/shared names the few contract fields it reads. The contract types still
// fit them: a contract change that breaks one fails this file's typecheck.
import { expectTypeOf, it } from "vitest";
import type { ServerProviderSkill, ThreadLinkedPullRequest, ThreadPullRequestLink } from "@goat2/contracts";
import type { matchInlineSkills } from "@goat2/client/inline-skills";
import type { LinkedPullRequestFields, ThreadPullRequestLinkFields } from "@goat2/client/thread-pull-requests";

it("contract types fit the fields @goat2/client reads", () => {
  expectTypeOf<ThreadPullRequestLink>().toExtend<ThreadPullRequestLinkFields>();
  expectTypeOf<ThreadLinkedPullRequest>().toExtend<LinkedPullRequestFields>();
  expectTypeOf<ServerProviderSkill>().toExtend<Parameters<typeof matchInlineSkills>[1][number]>();
});
