// @vitest-environment jsdom
// What the Changes tab and pull request surfaces keep after nothing shows it is bounded, and what is on screen is never dropped.
import { ProjectId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { appAtomRegistry } from "../rpc/atomRegistry.ts";
import { linkedPullRequestDetailAtom, MAX_KEPT_OBSERVATIONS, recordThreadPullRequestObservations, resetPullRequestObservationsForTests } from "./pullRequests.ts";
import { goat2DiffPreviewInput, installReviewHost, MAX_KEPT_DIFF_LISTS, reviewEnvironment, useGoat2DiffList } from "./review.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
const container = document.createElement("div");
let root: Root;
beforeEach(() => { root = createRoot(container); });
afterEach(() => { act(() => root.unmount()); resetPullRequestObservationsForTests(); });

describe("kept diff lists", () => {
  it("drops the oldest list nobody shows and keeps the one on screen", async () => {
    const client = {
      getSnapshot: () => ({ connection: "open" }), subscribe: () => () => {},
      vcsDiff: vi.fn(async () => ({ state: "ready", files: [], from: "a", to: "b" })),
    } as unknown as HostClient;
    const stop = installReviewHost(client);
    const input = (threadId: string) => goat2DiffPreviewInput({ cwd: "/repo", threadId, scope: "uncommitted", ignoreWhitespace: true });
    const read = async (threadId: string) => {
      const atom = reviewEnvironment.diffPreview({ environmentId: "goat2", input: input(threadId) } as never);
      const unmount = appAtomRegistry.mount(atom);
      await vi.waitFor(() => expect(AsyncResult.isSuccess(appAtomRegistry.get(atom))).toBe(true));
      unmount();
    };
    const held = new Map<string, boolean>();
    const Shown = ({ id }: { id: string }) => { held.set(id, useGoat2DiffList(input(id)) !== null); return null; };
    act(() => root.render(<Shown key="shown" id="shown" />));
    await act(() => read("shown"));
    await act(() => read("old"));
    for (let n = 0; n < MAX_KEPT_DIFF_LISTS; n++) await act(() => read("t" + n));
    act(() => root.render(["shown", "old", "t" + (MAX_KEPT_DIFF_LISTS - 1)].map((id) => <Shown key={id} id={id} />)));
    expect(held.get("shown")).toBe(true);
    expect(held.get("old")).toBe(false);
    expect(held.get("t" + (MAX_KEPT_DIFF_LISTS - 1))).toBe(true);
    stop();
  });
});

describe("kept pull requests", () => {
  const record = (number: number) => recordThreadPullRequestObservations({ pullRequest: {
    provider: "github", host: "github.com", repository: "goat-si/goat", number, title: "PR " + number, url: "https://github.com/goat-si/goat/pull/" + number,
    state: "open", isDraft: false, updatedAt: "2026-12-23T00:00:00.000Z",
  } } as unknown as Parameters<typeof recordThreadPullRequestObservations>[0], { cwd: "/repo" });
  const detail = (number: number) => linkedPullRequestDetailAtom({
    environmentId: GOAT2_ENVIRONMENT_ID, input: { projectId: ProjectId.make("forge"), host: "github.com", repository: "goat-si/goat", number },
  })!;

  it("drops the oldest one nobody shows and keeps the one on screen", () => {
    record(1);
    const unmount = appAtomRegistry.mount(detail(1));
    for (let n = 2; n < MAX_KEPT_OBSERVATIONS + 4; n++) record(n);
    expect(AsyncResult.isSuccess(appAtomRegistry.get(detail(1)))).toBe(true);
    expect(AsyncResult.isSuccess(appAtomRegistry.get(detail(2)))).toBe(false);
    expect(AsyncResult.isSuccess(appAtomRegistry.get(detail(MAX_KEPT_OBSERVATIONS + 3)))).toBe(true);
    unmount();
  });
});
