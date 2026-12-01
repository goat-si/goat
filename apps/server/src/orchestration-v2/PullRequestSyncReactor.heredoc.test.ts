import { ThreadId, type OrchestrationV2DomainEvent } from "@goat/contracts";
import { assert, describe, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import * as Ref from "effect/Ref";
import { TestClock } from "effect/testing";

import {
  NOW,
  commandRan,
  makeHarness,
  makeLink,
  makeSnapshot,
  makeThread,
  startAndSweep,
  type Harness,
} from "./testkit/pullRequestSync.fixture.ts";
import type * as PullRequestSyncReactor from "./PullRequestSyncReactor.ts";

const MERGING_THREAD = ThreadId.make("merging-thread");

const mergingSnapshot = () =>
  makeSnapshot([makeThread(MERGING_THREAD, { pullRequests: [makeLink(7, { state: "open" })] })]);

const linksFrom = Effect.fn("linksFrom")(function* (
  fixture: Harness,
  reactor: PullRequestSyncReactor.PullRequestSyncReactor["Service"],
  events: ReadonlyArray<OrchestrationV2DomainEvent>,
) {
  yield* Ref.set(fixture.linkCommands, []);
  yield* Queue.offerAll(fixture.domainEvents, [
    ...events,
    commandRan(MERGING_THREAD, "gh pr merge 7", undefined, "merge"),
  ]);
  yield* Queue.take(fixture.snapshotReads);
  yield* Queue.take(fixture.snapshotReads);
  yield* reactor.drain;
  return yield* Ref.get(fixture.linkCommands);
});

describe("PullRequestSyncReactor heredoc command parsing", () => {
  it.effect.each([
    {
      name: "a create after quoted heredoc text",
      input: "echo '<<EOF'; gh pr create --fill\ntrue",
      output: "<<EOF\nhttps://github.com/owner/repository/pull/31",
      linked: [31],
    },
    {
      name: "a create after a comment mentioning a heredoc",
      input: "# <<EOF\ngh pr create --fill\ntrue",
      output: "https://github.com/owner/repository/pull/32",
      linked: [32],
    },
    {
      name: "a create whose quoted heredoc body has a lone quote and mentions a listing command",
      input:
        'gh pr create --title "x" --body "$(cat <<\'EOF\'\nA 5" margin; see gh pr status\nuses gh api\nEOF\n)"',
      output: "https://github.com/owner/repository/pull/42",
      linked: [42],
    },
    {
      name: "a create whose multiline quoted heredoc body has a lone quote and mentions a listing command",
      input:
        'gh pr create --title "x" --body "$(\ncat <<\'EOF\'\nA 5" margin; see gh pr status\nuses gh api\nEOF\n)"',
      output: "https://github.com/owner/repository/pull/42",
      linked: [42],
    },
    {
      name: "a create whose body quote never closes around repeated heredoc substitutions",
      input: `gh pr create --body "${"$(<<A\nA\n".repeat(200)}`,
      output: "https://github.com/owner/repository/pull/42",
      linked: [42],
    },
    {
      name: "a create command in heredoc text beside escaped quotes",
      input: "echo \\' <<EOF \\'\ngh pr create --fill\nEOF\ngh pr view --json url --jq .url",
      output: "' '\nhttps://github.com/owner/repository/pull/31",
      linked: [],
    },
    {
      name: "a create command in heredoc text after an ANSI-C quote",
      input:
        "printf '%s\\n' $'it\\'s'; cat <<EOF\n'\ngh pr create --fill\nEOF\ngh pr view --json url --jq .url",
      output: "it's\nhttps://github.com/owner/repository/pull/124",
      linked: [],
    },
    {
      name: "a create command in heredoc text after an escaped space before #",
      input: "echo \\ # <<EOF\ngh pr create --fill\nEOF\ngh pr view --json url --jq .url",
      output: " #\nhttps://github.com/owner/repository/pull/124",
      linked: [],
    },
    {
      name: "a create beside a named read after a comment with an apostrophe",
      input:
        "# don't treat <<EOF as code\ngh pr create --fill >/dev/null\ngh pr view 31 --json url --jq .url",
      output: "https://github.com/owner/repository/pull/31",
      linked: [],
    },
    {
      name: "a create beside a named read after heredoc text with an apostrophe",
      input:
        "echo '<<FAKE'; cat <<EOF\n'\nEOF\ngh pr create --fill >/dev/null\ngh pr view 31 --json url --jq .url",
      output: "<<FAKE\n'\nhttps://github.com/owner/repository/pull/31",
      linked: [],
    },
  ])("links what the command created: $name", ({ input, output, linked }) =>
    Effect.scoped(
      Effect.gen(function* () {
        yield* TestClock.setTime(Date.parse(NOW));
        const fixture = yield* makeHarness({ snapshot: mergingSnapshot() });

        yield* Effect.gen(function* () {
          const reactor = yield* startAndSweep(fixture);
          const child = ThreadId.make("delegated-child");
          const links = yield* linksFrom(fixture, reactor, [commandRan(child, input, output)]);

          assert.deepStrictEqual(
            links.map((command) => [command.threadId, command.number, command.source]),
            linked.map((number) => [child, number, "created"]),
          );
        }).pipe(Effect.provide(fixture.layer));
      }),
    ),
  );
});
