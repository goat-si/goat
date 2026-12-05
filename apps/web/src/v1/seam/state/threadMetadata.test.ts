// @vitest-environment jsdom
import { afterEach, expect, it } from "vitest";
import { appAtomRegistry } from "../../rpc/atomRegistry";
import { GOAT2_ENVIRONMENT_ID } from "../goat2/environment";
import { timelineHostAtom } from "../goat2/timeline/hostItems";
import { threadEnvironment } from "./threads";

afterEach(() => appAtomRegistry.set(timelineHostAtom, null));

it("acknowledges only the branch and worktree path already on the card", async () => {
  const card = { id: "t", workspace: { branch: "feature", worktreePath: null } };
  appAtomRegistry.set(timelineHostAtom, { getSnapshot: () => ({ connection: "open", state: { cards: { t: card } } }) } as never);
  const run = (input: unknown) => threadEnvironment.updateMetadata.run(null as never, { environmentId: GOAT2_ENVIRONMENT_ID, input });
  expect((await run({ threadId: "t", branch: "feature", worktreePath: null }))._tag).toBe("Success");
  expect((await run({ threadId: "t", branch: "other", worktreePath: null }))._tag).not.toBe("Success");
  expect((await run({ threadId: "t", branch: "feature", worktreePath: null, title: "new" }))._tag).not.toBe("Success");
});

it("sends a guarded workspace change for a different worktree", async () => {
  const sent: unknown[] = [];
  const card = { id: "t", workspace: { branch: "main", worktreePath: null } };
  appAtomRegistry.set(timelineHostAtom, {
    getSnapshot: () => ({ connection: "open", state: { cards: { t: card } } }),
    command: async (frame: unknown) => { sent.push(frame); return { ok: true }; },
  } as never);
  const result = await threadEnvironment.updateMetadata.run(null as never, { environmentId: GOAT2_ENVIRONMENT_ID,
    input: { threadId: "t", branch: "feature", worktreePath: "/sibling" } });
  expect(result._tag).toBe("Success");
  expect(sent).toEqual([{ type: "change_thread_workspace", threadId: "t",
    workspaceStrategy: { type: "existing_worktree", worktreePath: "/sibling", branch: "feature" },
    expectedWorktreePath: null, expectedBranch: "main" }]);
});
