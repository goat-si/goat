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
import { appAtomRegistry } from "../../../rpc/atomRegistry";
import { projectEnvironment } from "../../state/projects.ts";
import { MarkdownFileLink } from "../../components/chat/MarkdownFileLink.tsx";
import { threadKey } from "../../../../host/threadIdentity.ts";
import { parseThreadLinkHref } from "../../packages/shared/src/threadLinks.ts";
import { MarkdownThreadLink } from "../../components/chat/MarkdownThreadLink.tsx";
import { setGoat2Navigator } from "../../npm/tanstack-react-router.tsx";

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

  it("ProposedPlanCard workspace save runs v1's writeFile through the timeline's client and refuses paths outside", async () => {
    const command = vi.fn(async (body: Record<string, unknown>) => {
      if (body.type === "workspace_write_file") {
        return { ok: true, value: { workspaceFileWritten: { relativePath: body.relativePath, version: "v2" } } };
      }
      return { ok: false, error: { message: "refused" } };
    });
    const snapshot = { state: emptyState(), connection: "open" as const, fromCache: false, outbox: [], demo: null };
    const fakeClient = {
      command,
      workspaceWriteFile: (input: Record<string, unknown>) => command({ type: "workspace_write_file", ...input }),
      getSnapshot: () => snapshot,
      subscribe: () => () => {},
      watchWorkspace: () => ({ update: () => {}, close: () => {} }),
      setDocumentHidden: () => {},
    } as unknown as HostClient;
    const save = (relativePath: string) =>
      projectEnvironment.writeFile.run(appAtomRegistry, {
        environmentId: EnvironmentId.make("goat2-local"),
        input: { threadId: ThreadId.make("thread-1"), cwd: "/repo", relativePath, contents: "# Plan\n" },
      });
    const uninstall = installTimelineHost(fakeClient);
    try {
      const ok = await save("docs/plan#1.md");
      expect((await save("./docs/a..b.md"))._tag).toBe("Success");
      expect(ok._tag).toBe("Success");
      if (ok._tag === "Success") expect(ok.value.relativePath).toBe("docs/plan#1.md");
      expect(command).toHaveBeenCalledWith({
        type: "workspace_write_file",
        threadId: "thread-1",
        cwd: "/repo",
        relativePath: "docs/plan#1.md",
        contents: "# Plan\n",
      });
      command.mockClear();
      for (const outside of ["../outside.md", "docs/../../x.md", "/etc/x.md", "~/x.md", "C:\\x.md", "..\\x.md", "a/.. /x.md", "a/. ./x.md", ".../x.md"]) {
        const refused = await save(outside);
        expect(refused._tag, outside).toBe("Failure");
        if (refused._tag === "Failure") {
          expect(JSON.stringify(refused.cause), outside).toContain("workspace_path_outside_root");
        }
      }
      expect(command).not.toHaveBeenCalled();
    } finally {
      uninstall();
    }

    const disconnected = await save("docs/plan.md");
    expect(disconnected._tag).toBe("Failure");
  });

  it("MarkdownFileLink opens files in right panel on click and stays a plain link-style chip when inert", () => {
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
    // Drawn as v1's file link (MarkdownFileLink.tsx:345-393 @ GOAT 1 HEAD): a ContextChip, not an inline code pill.
    expect(inertHost.querySelector("code")).toBeNull();
    expect(inertHost.querySelector('[data-context-chip-appearance="link"]')?.textContent).toBe("README.md");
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
      setDocumentHidden: () => {},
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

    // Remote composer thread chip resolves the peer machine's card and routes to /<host>/<threadId>.
    const remoteKey = threadKey("t-linked", { nodeId: "m2" });
    state.cards[remoteKey] = {
      ...state.cards["t-linked"]!,
      title: "Remote Mac Studio thread",
      machine: { nodeId: "m2", name: "Mac Studio" },
    } as never;
    const parsedRemote = parseThreadLinkHref("thread:m2:t-linked");
    expect(parsedRemote).toBe("thread:m2:t-linked");
    const remoteHost = render(
      <HostProvider value={{ client: fakeClient, now: () => new Date(), desktop: false, build: null }}>
        <MarkdownThreadLink
          environmentId={EnvironmentId.make("goat2-local")}
          threadId={parsedRemote!}
          label="Thread: Remote Mac Studio thread"
          markdown="[Thread: Remote Mac Studio thread](thread:m2:t-linked)"
        />
      </HostProvider>,
    );
    const remoteBtn = remoteHost.querySelector<HTMLButtonElement>('[data-markdown-thread-host="m2"]');
    expect(remoteBtn?.textContent).toBe("Remote Mac Studio thread");
    act(() => remoteBtn!.click());
    expect(navigated.at(-1)).toEqual({ to: "/m2/t-linked" });
  });
});
