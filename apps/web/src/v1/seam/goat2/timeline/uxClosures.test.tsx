// @vitest-environment jsdom
import { createElement, act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId, ThreadId } from "@goat/contracts";
import type { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { emptyState } from "../../../../host/store.ts";
import { installTimelineHost } from "./hostItems.ts";
import { ScrollToEndButton } from "./TimelineOverlays.tsx";
import { runWriteWorkspaceFile } from "../../state/projects.ts";
import { MarkdownFileLink } from "../../components/chat/MarkdownFileLink.tsx";
import { MarkdownThreadLink } from "../../components/chat/MarkdownThreadLink.tsx";
import { setGoat2Navigator } from "../../npm/tanstack-react-router.tsx";
import { V1FilesSurface } from "../files/V1FilesSurface.tsx";
import { V1I18n } from "../i18n.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return Object.assign(host, {
    rerender(next: ReturnType<typeof createElement>) {
      act(() => root.render(next));
    },
  });
}

describe("Timeline UX closures", () => {
  it("ScrollToEndButton renders pill and triggers onScrollToEnd", () => {
    const onScrollToEnd = vi.fn();
    const host = render(createElement(ScrollToEndButton, { bottom: 16, onScrollToEnd }));
    const btn = host.querySelector<HTMLButtonElement>("[data-scroll-to-end]");
    expect(btn).not.toBeNull();
    expect(btn?.textContent).toContain("Scroll to end");
    act(() => btn!.click());
    expect(onScrollToEnd).toHaveBeenCalledTimes(1);
  });

  it("ProposedPlanCard workspace save calls workspace_write_file and guards path traversal", async () => {
    const command = vi.fn(async (body: Record<string, unknown>) => {
      if (body.type === "workspace_write_file") {
        return { ok: true, value: { workspaceFileWritten: { relativePath: body.relativePath } } };
      }
      return { ok: false, error: { message: "refused" } };
    });
    const snapshot = { state: emptyState(), connection: "open" as const, fromCache: false, outbox: [], demo: null };
    const fakeClient = {
      command,
      getSnapshot: () => snapshot,
      subscribe: () => () => {},
      watchWorkspace: () => ({ update: () => {}, close: () => {} }),
      workspaceListEntries: async () => ({
        ok: true,
        value: { workspaceListing: { entries: [], truncated: false } },
      }),
    } as unknown as HostClient;
    const uninstall = installTimelineHost(fakeClient);
    try {
      const ok = await runWriteWorkspaceFile({
        input: { cwd: "/repo", relativePath: "docs/plan.md", contents: "# Plan\n" },
      });
      expect(ok._tag).toBe("Success");
      if (ok._tag === "Success") expect(ok.value.relativePath).toBe("docs/plan.md");
      expect(command).toHaveBeenCalledWith({
        type: "workspace_write_file",
        cwd: "/repo",
        relativePath: "docs/plan.md",
        contents: "# Plan\n",
      });

      const traversal = await runWriteWorkspaceFile({
        input: { cwd: "/repo", relativePath: "../outside.md", contents: "# Bad" },
      });
      expect(traversal._tag).toBe("Failure");
    } finally {
      uninstall();
    }

    const disconnected = await runWriteWorkspaceFile({
      input: { cwd: "/repo", relativePath: "docs/plan.md", contents: "# Plan" },
    });
    expect(disconnected._tag).toBe("Failure");
  });

  it("MarkdownFileLink opens files in right panel on click and stays code when inert", () => {
    const onOpenInPanel = vi.fn();
    const host = render(
      createElement(MarkdownFileLink, {
        label: "src/App.tsx:42",
        panelPath: "src/App.tsx",
        targetPath: "src/App.tsx:42",
        line: 42,
        onOpenInPanel,
      }),
    );
    const btn = host.querySelector<HTMLButtonElement>('[data-markdown-file-link="src/App.tsx"]');
    expect(btn).not.toBeNull();
    act(() => btn!.click());
    expect(onOpenInPanel).toHaveBeenCalledWith("src/App.tsx");

    cleanup?.();
    const inertHost = render(createElement(MarkdownFileLink, { label: "README.md" }));
    expect(inertHost.querySelector("button")).toBeNull();
    expect(inertHost.querySelector("code")?.textContent).toBe("README.md");
  });

  it("MarkdownThreadLink resolves card title and navigates to linked thread", () => {
    const navigated: Array<{ to?: string }> = [];
    setGoat2Navigator((options) => {
      navigated.push({ ...(options.to ? { to: options.to } : {}) });
    });

    const state = emptyState();
    state.cards["t-linked"] = {
      id: "t-linked",
      kind: "user",
      title: "Fix auth token refresh",
      projectId: null,
      botId: null,
      parent: null,
      engine: {
        providerInstanceId: "codex",
        modelSelection: { instanceId: "codex", model: "gpt-5" },
        runtimeMode: "full-access",
        cwd: "/repo",
      },
      engineRef: null,
      status: "idle",
      needsYou: null,
      latestAnswerExcerpt: "",
      children: { running: 0, waiting: 0, total: 0 },
      followUpMode: "queue",
      archivedAt: null,
      updatedAt: "2026-11-30T00:00:00Z",
      epoch: 1,
      appliedSeq: 1,
      cardSeq: 1,
    } as never;

    const snapshot = { state, connection: "open" as const, fromCache: false, outbox: [], demo: null };
    const fakeClient = {
      getSnapshot: () => snapshot,
      subscribe: () => () => {},
    } as unknown as HostClient;

    const host = render(
      <HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}>
        <MarkdownThreadLink
          environmentId={EnvironmentId.make("goat2-local")}
          threadId={ThreadId.make("t-linked")}
          label="fallback label"
          markdown="[fallback](goat-thread://v1/t-linked)"
        />
      </HostProvider>,
    );

    const btn = host.querySelector<HTMLButtonElement>('[data-markdown-thread-link="t-linked"]');
    expect(btn).not.toBeNull();
    expect(btn?.textContent).toBe("Fix auth token refresh");
    act(() => btn!.click());
    expect(navigated).toEqual([{ to: "/goat2-local/t-linked" }]);
  });

  it("V1FilesSurface scrolls highlighted line into view without refetching when only line changes", async () => {
    const command = vi.fn(async (body: Record<string, unknown>) => {
      if (body.type === "workspace_read_file") {
        return {
          ok: true,
          value: {
            workspaceFile: {
              relativePath: "src/app.ts",
              contents: "line1\nline2\nline3\nline4",
              truncated: false,
            },
          },
        };
      }
      return { ok: false };
    });
    const snapshot = { state: emptyState(), connection: "open" as const, fromCache: false, outbox: [], demo: null };
    const fakeClient = {
      command,
      getSnapshot: () => snapshot,
      subscribe: () => () => {},
      watchWorkspace: () => ({ update: () => {}, close: () => {} }),
      workspaceListEntries: async () => ({
        ok: true,
        value: { workspaceListing: { entries: [], truncated: false } },
      }),
    } as unknown as HostClient;

    const scrollSpy = vi.fn();
    const origScrollIntoView = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = scrollSpy;
    try {
      const host = render(
        <V1I18n>
          <HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}>
            <V1FilesSurface
              cwd="/repo"
              surfaceId="s-files-test"
              initialPath="src/app.ts"
              initialLine={2}
              initialRevealId={1}
            />
          </HostProvider>
        </V1I18n>,
      );

      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(command).toHaveBeenCalledTimes(1);
      expect(host.querySelector('[data-file-line="2"]')?.getAttribute("data-highlighted")).toBe("true");
      expect(scrollSpy).toHaveBeenCalledTimes(1);

      // Update only initialLine on the same file: must NOT refetch workspace_read_file, must scroll new line
      host.rerender(
        <V1I18n>
          <HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}>
            <V1FilesSurface
              cwd="/repo"
              surfaceId="s-files-test"
              initialPath="src/app.ts"
              initialLine={4}
              initialRevealId={2}
            />
          </HostProvider>
        </V1I18n>,
      );

      expect(command).toHaveBeenCalledTimes(1);
      expect(host.querySelector('[data-file-line="4"]')?.getAttribute("data-highlighted")).toBe("true");
      expect(scrollSpy).toHaveBeenCalledTimes(2);
    } finally {
      Element.prototype.scrollIntoView = origScrollIntoView;
    }
  });
});
