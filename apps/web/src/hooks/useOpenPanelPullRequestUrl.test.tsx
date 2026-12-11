// @vitest-environment jsdom
import { scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import { resolveThreadReferenceCopyTarget } from "@goat2/client-runtime/thread-reference";
import { ThreadId, type ScopedThreadRef } from "@goat2/contracts";
import type { PullRequestSummary } from "@goat2/contracts-rs";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useOpenPanelPullRequestUrl } from "./useOpenPanelPullRequestUrl";
import { useRightPanelStore } from "../rightPanelStore";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { installForgePort, type ForgePort } from "../forge/forgePort";
import { installPalettePort, type PaletteHostPort } from "../palette/palettePort";
import { resetPullRequestObservationsForTests } from "../state/pullRequests";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

describe("useOpenPanelPullRequestUrl seam", () => {
  const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t-copy-pr"));
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    useRightPanelStore.setState({ byThreadKey: {}, userActionRevisionByThreadKey: {}, closeRevisionByThreadKey: {} });
    resetPullRequestObservationsForTests();
    installForgePort(null);
    installPalettePort(null);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
    resetPullRequestObservationsForTests();
    installForgePort(null);
    installPalettePort(null);
  });

  function readHook(ref: ScopedThreadRef | null): { current: string | null | undefined } {
    const out: { current: string | null | undefined } = { current: undefined };
    function Harness() {
      out.current = useOpenPanelPullRequestUrl(ref);
      return null;
    }
    act(() => {
      root.render(<Harness />);
    });
    return out;
  }

  it("returns undefined when no PR detail tab is active so copy-reference falls back to thread ID", () => {
    expect(readHook(null).current).toBeUndefined();
    expect(readHook(threadRef).current).toBeUndefined();

    // Non-PR right panel tab active
    act(() => {
      useRightPanelStore.getState().open(threadRef, "diff");
    });
    const url = readHook(threadRef).current;
    expect(url).toBeUndefined();
    expect(
      resolveThreadReferenceCopyTarget({
        threadId: threadRef.threadId,
        openPanelPullRequestUrl: url,
      }),
    ).toMatchObject({ kind: "thread", value: threadRef.threadId });
  });

  it("returns the active PR tab URL when a PR tab is open and undefined when panel is closed", () => {
    const prUrl = "https://github.com/goat-si/goat/pull/7712";
    useRightPanelStore.getState().openPullRequest(threadRef, {
      projectId: "forge",
      host: "github.com",
      repository: "goat-si/goat",
      number: 7712,
      url: prUrl,
    });

    const out = readHook(threadRef);
    expect(out.current).toBe(prUrl);
    expect(
      resolveThreadReferenceCopyTarget({
        threadId: threadRef.threadId,
        openPanelPullRequestUrl: out.current,
      }),
    ).toMatchObject({ kind: "pull-request", value: prUrl });

    act(() => {
      useRightPanelStore.getState().close(threadRef);
    });
    expect(out.current).toBeUndefined();
  });

  it("constructs fallback URL from public host when surface.url is absent and returns null for unknown host", () => {
    useRightPanelStore.getState().openPullRequest(threadRef, {
      projectId: "forge",
      host: "github.com",
      repository: "goat-si/goat",
      number: 55,
    });
    expect(readHook(threadRef).current).toBe("https://github.com/goat-si/goat/pull/55");

    act(() => {
      useRightPanelStore.getState().openPullRequest(threadRef, {
        projectId: "forge",
        host: "internal.example.invalid",
        repository: "org/repo",
        number: 7,
      });
    });
    expect(readHook(threadRef).current).toBeNull();
  });

  it("prefers the live observed PR URL once loaded from forgePort", async () => {
    const liveSummary: PullRequestSummary = {
      host: "internal.example.invalid",
      repository: "org/repo",
      number: 7,
      url: "https://internal.example.invalid/org/repo/pull/7",
      state: "open",
      title: "Live PR",
      headBranch: "feat/live",
      baseBranch: "main",
      isDraft: false,
      updatedAt: "2026-12-01T10:00:00Z",
      syncedAt: "2026-12-01T10:00:00Z",
    };
    const port: ForgePort = {
      isEnabled: () => true,
      getVersion: () => 1,
      subscribe: () => () => {},
      getGitStatus: async () => {
        throw new Error("unused");
      },
      initGit: async () => { throw new Error("not used"); },
      runGitAction: async () => {
        throw new Error("unused");
      },
      getThreadPullRequest: async () => ({ pullRequest: null }),
      getPullRequest: async () => ({ summary: liveSummary }),
      subscribePullRequest: () => () => {},
    };
    installForgePort(port);
    installPalettePort({ cwd: "/repo" } as unknown as PaletteHostPort);

    useRightPanelStore.getState().openPullRequest(threadRef, {
      projectId: "forge",
      host: "internal.example.invalid",
      repository: "org/repo",
      number: 7,
    });

    const out = readHook(threadRef);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(out.current).toBe("https://internal.example.invalid/org/repo/pull/7");
  });
});
