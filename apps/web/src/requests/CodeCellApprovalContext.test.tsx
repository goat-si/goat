// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import type { CodeCellApprovalMeta } from "@goat2/contracts-rs";
import { useV1RequestDock } from "../surfaces.ts";
import { item } from "../host/fakeHost.ts";
import { DOCK_PANELS } from "../dock/deferredDockPanels.tsx";
import {
  CodeCellApprovalContext,
  fetchCodeCellScript,
  type CodeCellScriptFetcher,
} from "./CodeCellApprovalContext.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let activeRoot: Root | null = null;
let activeHost: HTMLDivElement | null = null;

afterEach(() => {
  if (activeRoot) {
    const root = activeRoot;
    act(() => root.unmount());
    activeRoot = null;
  }
  if (activeHost) {
    activeHost.remove();
    activeHost = null;
  }
  delete window.goat2Host;
  vi.restoreAllMocks();
});

function mountContext(props: {
  threadId: string | null;
  meta: CodeCellApprovalMeta;
  fetchScript?: CodeCellScriptFetcher;
}): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  activeHost = container;
  activeRoot = root;
  act(() => {
    root.render(<CodeCellApprovalContext {...props} />);
  });
  return container;
}

const SAMPLE_META: CodeCellApprovalMeta = {
  cellId: "cell-42",
  lineageId: "lin-7",
  blockedStep: 2,
  blockedPath: "worktree.remove",
  blockedLine: 4,
  blockedArgsSummary: '{"worktreePath":"/repo/.wt/feature","force":true}',
  completedSteps: [
    { stepIndex: 0, path: "worktree.list", status: "ok" },
    { stepIndex: 1, path: "thread.read", status: "ok", key: "codecell:lin-7:step:1" },
  ],
  scriptBlobId: "blob-abc-123",
};

const SAMPLE_SCRIPT = [
  'const wts = await goat.call("worktree.list", {});',
  'const info = await goat.call("thread.read", { threadId: "t-1" });',
  "// Step 3 requires approval",
  'await goat.call("worktree.remove", { worktreePath: wts[0].path, force: true });',
  "return { done: true };",
].join("\n");

beforeAll(async () => { await Promise.all(DOCK_PANELS.map((panel) => panel.preload())); });

describe("CodeCellApprovalContext", () => {
  it("renders primary blocked call path, args summary, step index, completed steps, and 1-call scope notice", () => {
    const fetchScript = vi.fn<CodeCellScriptFetcher>().mockResolvedValue(SAMPLE_SCRIPT);
    const dom = mountContext({ threadId: "t-1", meta: SAMPLE_META, fetchScript });

    expect(dom.querySelector("[data-code-cell-blocked-path]")?.textContent).toBe("worktree.remove");
    expect(dom.querySelector("[data-code-cell-step]")?.textContent).toBe("Step #3");
    expect(dom.querySelector("[data-code-cell-line]")?.textContent).toBe("Line 4");
    expect(dom.querySelector("[data-code-cell-args-label]")?.textContent).toBe("Effective arguments");
    expect(dom.querySelector("[data-code-cell-args-truncated]")).toBeNull();
    expect(dom.querySelector("[data-code-cell-args]")?.textContent).toBe(SAMPLE_META.blockedArgsSummary);
    expect(dom.querySelector("[data-code-cell-scope-notice]")?.textContent).toBe(
      "Approving applies to this single call only.",
    );

    const completed = dom.querySelector("[data-code-cell-completed-steps]");
    expect(completed?.textContent).toContain("2 prior steps completed");
    expect(completed?.textContent).toContain("#1");
    expect(completed?.textContent).toContain("worktree.list");
    expect(completed?.textContent).toContain("#2");
    expect(completed?.textContent).toContain("thread.read");

    // Collapsed by default: never fetches until the user explicitly opens full script.
    const toggle = dom.querySelector<HTMLButtonElement>("[data-code-cell-script-toggle]");
    expect(toggle).not.toBeNull();
    expect(toggle!.textContent).toBe("Show full script");
    expect(toggle!.getAttribute("aria-expanded")).toBe("false");
    expect(dom.querySelector("[data-code-cell-script-panel]")).toBeNull();
    expect(fetchScript).not.toHaveBeenCalled();
  });

  it("fetches script once on expand, renders numbered lines, and highlights blockedLine", async () => {
    const fetchScript = vi.fn<CodeCellScriptFetcher>().mockResolvedValue(SAMPLE_SCRIPT);
    const dom = mountContext({ threadId: "t-1", meta: SAMPLE_META, fetchScript });

    const toggle = dom.querySelector<HTMLButtonElement>("[data-code-cell-script-toggle]")!;
    await act(async () => {
      toggle.click();
    });

    expect(fetchScript).toHaveBeenCalledTimes(1);
    expect(fetchScript).toHaveBeenCalledWith("t-1", "blob-abc-123");
    expect(toggle.textContent).toBe("Hide full script");
    expect(toggle.getAttribute("aria-expanded")).toBe("true");

    const lines = dom.querySelectorAll<HTMLElement>("[data-script-line]");
    expect(lines).toHaveLength(5);
    expect(lines[0]!.textContent).toContain("1");
    expect(lines[0]!.textContent).toContain('goat.call("worktree.list"');
    expect(lines[0]!.getAttribute("data-blocked-line")).toBeNull();

    const highlighted = dom.querySelectorAll<HTMLElement>('[data-blocked-line="true"]');
    expect(highlighted).toHaveLength(1);
    expect(highlighted[0]!.getAttribute("data-script-line")).toBe("4");
    expect(highlighted[0]!.textContent).toContain("worktree.remove");
    // Recessed Precision INV-02: no 2px left warning accent stripe; uses tonal container + top warning badge.
    expect(highlighted[0]!.style.borderLeft).toBe("");
    expect(dom.querySelector("[data-code-cell-warning-badge]")).not.toBeNull();

    // Collapse and re-expand without re-fetching.
    await act(async () => {
      toggle.click();
    });
    expect(dom.querySelector("[data-code-cell-script-panel]")).toBeNull();
    await act(async () => {
      toggle.click();
    });
    expect(fetchScript).toHaveBeenCalledTimes(1);
    expect(dom.querySelectorAll('[data-blocked-line="true"]')).toHaveLength(1);
  });

  it("handles null / 404 expired script gracefully", async () => {
    const fetchScript = vi.fn<CodeCellScriptFetcher>().mockResolvedValue(null);
    const dom = mountContext({ threadId: "t-1", meta: SAMPLE_META, fetchScript });

    const toggle = dom.querySelector<HTMLButtonElement>("[data-code-cell-script-toggle]")!;
    await act(async () => {
      toggle.click();
    });

    expect(fetchScript).toHaveBeenCalledTimes(1);
    const notice = dom.querySelector("[data-code-cell-script-unavailable]");
    expect(notice).not.toBeNull();
    expect(notice!.textContent).toBe("Script preview is no longer available (already cleared).");
  });

  it("omits the full-script toggle when scriptBlobId is absent", () => {
    const metaWithoutBlob: CodeCellApprovalMeta = {
      cellId: "cell-99",
      lineageId: "lin-9",
      blockedStep: 0,
      blockedPath: "project.delete",
      blockedArgsSummary: '{"projectId":"p1"}',
    };
    const dom = mountContext({ threadId: "t-1", meta: metaWithoutBlob });

    expect(dom.querySelector("[data-code-cell-blocked-path]")?.textContent).toBe("project.delete");
    expect(dom.querySelector("[data-code-cell-script-toggle]")).toBeNull();
  });

  it("renders Truncated badge only when blockedArgsSummary ends with a truncation marker", () => {
    const truncatedEllipsis: CodeCellApprovalMeta = {
      ...SAMPLE_META,
      blockedArgsSummary: '{"payload":"aaaa… (truncated)',
    };
    const domEllipsis = mountContext({ threadId: "t-1", meta: truncatedEllipsis });
    expect(domEllipsis.querySelector("[data-code-cell-args-label]")?.textContent).toBe(
      "Effective arguments",
    );
    expect(domEllipsis.querySelector("[data-code-cell-args-truncated]")?.textContent).toBe(
      "Truncated",
    );
    expect(domEllipsis.querySelector("[data-code-cell-args]")?.textContent).toBe(
      truncatedEllipsis.blockedArgsSummary,
    );

    // Unmount and verify ASCII "... (truncated)" marker as well.
    act(() => activeRoot!.unmount());
    activeHost!.remove();
    activeRoot = null;
    activeHost = null;

    const truncatedDots: CodeCellApprovalMeta = {
      ...SAMPLE_META,
      blockedArgsSummary: '{"payload":"bbbb... (truncated)',
    };
    const domDots = mountContext({ threadId: "t-1", meta: truncatedDots });
    expect(domDots.querySelector("[data-code-cell-args-label]")?.textContent).toBe(
      "Effective arguments",
    );
    expect(domDots.querySelector("[data-code-cell-args-truncated]")?.textContent).toBe("Truncated");

    // Unmount and verify non-truncated summary omits the Truncated badge.
    act(() => activeRoot!.unmount());
    activeHost!.remove();
    activeRoot = null;
    activeHost = null;

    const domFull = mountContext({ threadId: "t-1", meta: SAMPLE_META });
    expect(domFull.querySelector("[data-code-cell-args-label]")?.textContent).toBe(
      "Effective arguments",
    );
    expect(domFull.querySelector("[data-code-cell-args-truncated]")).toBeNull();
  });

  it("default fetchCodeCellScript calls host endpoint with Bearer token and maps 404 to null", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:4321/ws", token: "secret-ui-token" };
    const fetchMock = vi
      .spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(
        new Response(JSON.stringify({ script: "return 1;" }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        }),
      )
      .mockResolvedValueOnce(new Response("Not found", { status: 404 }));

    const okScript = await fetchCodeCellScript("thread/1", "blob/2");
    expect(okScript).toBe("return 1;");
    expect(fetchMock).toHaveBeenNthCalledWith(
      1,
      "http://127.0.0.1:4321/api/threads/thread%2F1/code-cell-scripts/blob%2F2",
      expect.objectContaining({
        method: "GET",
        cache: "no-store",
        headers: expect.objectContaining({
          Accept: "application/json",
          Authorization: "Bearer secret-ui-token",
        }),
      }),
    );

    const missingScript = await fetchCodeCellScript("thread/1", "blob-gone");
    expect(missingScript).toBeNull();
  });
});

describe("useV1RequestDock with codeCellApproval", () => {
  const T = "2026-12-01T12:00:00.000Z";

  function DockHarness({
    openRequests,
    requestItems,
    fetchScript,
  }: {
    openRequests: Parameters<typeof useV1RequestDock>[0]["openRequests"];
    requestItems: Parameters<typeof useV1RequestDock>[0]["requestItems"];
    fetchScript: CodeCellScriptFetcher;
  }) {
    const dock = useV1RequestDock({
      threadId: "t-1",
      openRequests,
      requestItems,
      draft: "",
      setDraft: () => {},
      resolve: async () => null,
      renderCodeCellApproval: (meta) => (
        <CodeCellApprovalContext threadId="t-1" meta={meta} fetchScript={fetchScript} />
      ),
    });
    return <div>{dock.drawer}</div>;
  }

  it("strips acceptForSession / acceptAlways and renders CodeCellApprovalContext inside the approval drawer", () => {
    const fetchScript = vi.fn<CodeCellScriptFetcher>().mockResolvedValue(SAMPLE_SCRIPT);
    const approvalItem = item("t-1", "r1", "it-cc", T, {
      type: "approval_request",
      requestId: "req-cc",
      requestKind: "permission",
      prompt: "worktree.remove",
      reason: "Code Mode call requires human approval.",
      options: [
        { decision: "accept", label: "Approve" },
        { decision: "acceptForSession", label: "Always allow this session" },
        { decision: "acceptAlways", label: "Always allow" },
        { decision: "decline", label: "Decline" },
      ],
    });

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    activeHost = container;
    activeRoot = root;
    act(() => {
      root.render(
        <DockHarness
          openRequests={[
            {
              requestId: "req-cc",
              runId: "r1",
              itemId: "it-cc",
              kind: "approval",
              summary: "Approve worktree.remove?",
              at: T,
              codeCellApproval: SAMPLE_META,
            },
          ]}
          requestItems={{ "req-cc": approvalItem }}
          fetchScript={fetchScript}
        />,
      );
    });

    // Only single-call actions (Approve, Decline) exist; no session/always overflow menu is offered.
    const buttonTexts = Array.from(container.querySelectorAll("button")).map((b) => b.textContent?.trim());
    expect(buttonTexts).toContain("Approve");
    expect(buttonTexts).toContain("Decline");
    expect(buttonTexts).not.toContain("Always allow this session");
    expect(buttonTexts).not.toContain("Always allow");
    expect(container.querySelector('button[aria-label="More approval options"]')).toBeNull();

    // CodeCellApprovalContext is rendered inside the drawer with collapsed script preview.
    expect(container.querySelector("[data-code-cell-approval-context]")).not.toBeNull();
    expect(container.querySelector("[data-code-cell-blocked-path]")?.textContent).toBe("worktree.remove");
    expect(container.querySelector("[data-code-cell-scope-notice]")?.textContent).toBe(
      "Approving applies to this single call only.",
    );
    expect(fetchScript).not.toHaveBeenCalled();
  });
});
