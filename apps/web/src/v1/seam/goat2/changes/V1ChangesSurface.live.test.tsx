// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { scopeThreadRef, scopedThreadKey } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import type { ClientFrame, DiffList, HostFrame } from "../../../../host/wire.ts";
import { HostClient } from "../../../../host/client.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../../host/transport.ts";
import { useDiffPanelStore } from "../../../diffPanelStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import {
  setGoat2FilesClient,
  WORKSPACE_MUTATION_DEBOUNCE_MS,
  writeWorkspaceFile,
} from "../files/hostFiles.ts";
import { createHostForgePort } from "../forge/forgePort.ts";
import { useChangesScopeStore } from "../../state/review.ts";
import { useChangesFilterStore } from "./changesFilterStore.ts";

const capturedProps: Array<{
  readonly workspaceMutationId: string | null;
  readonly revealFileRequest?: { readonly filePath: string; readonly requestId: number } | null;
}> = [];

vi.mock("../../../components/DiffPanel", () => ({
  default: (props: {
    readonly workspaceMutationId: string | null;
    readonly revealFileRequest?: { readonly filePath: string; readonly requestId: number } | null;
  }) => {
    capturedProps.push({
      workspaceMutationId: props.workspaceMutationId,
      revealFileRequest: props.revealFileRequest ?? null,
    });
    return (
      <div
        data-mock-diff-panel=""
        data-mutation-id={props.workspaceMutationId ?? ""}
        data-reveal-path={props.revealFileRequest?.filePath ?? ""}
        data-reveal-id={String(props.revealFileRequest?.requestId ?? 0)}
      />
    );
  },
}));

import { V1ChangesSurface } from "./V1ChangesSurface.tsx";

const FILES: DiffList["files"] = [
  { path: "src/a.ts", previousPath: null, changeType: "change", additions: 5, deletions: 2 },
  { path: "src/z-deferred.ts", previousPath: null, changeType: "new", additions: 14, deletions: 0 },
];

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  capturedProps.length = 0;
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  setGoat2FilesClient(null);
  useChangesFilterStore.setState({ byThreadId: {} });
  useDiffPanelStore.setState({ byThreadKey: {}, branchBaseRefByThreadKey: {} });
  useChangesScopeStore.setState({ threadScope: {} });
  vi.useRealTimers();
});

function makeHarness() {
  const sent: ClientFrame[] = [];
  let frameCb: ((frame: HostFrame) => void) | null = null;
  let stateCb: ((state: ConnectionState) => void) | null = null;
  const transport: Transport = {
    state: "open",
    send(frame) {
      sent.push(frame);
    },
    onFrame(cb) {
      frameCb = cb;
      return () => {
        frameCb = null;
      };
    },
    onState(cb) {
      stateCb = cb;
      return () => {
        stateCb = null;
      };
    },
    close() {},
  };
  const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });
  return {
    client,
    sent,
    emit: (frame: HostFrame) => frameCb?.(frame),
    setState: (state: ConnectionState) => stateCb?.(state),
  };
}

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("V1ChangesSurface live invalidation & all-scope file-jump routing", () => {
  it("routes file-jump chip clicks through DiffPanel revealFileRequest across uncommitted, thread, branch, and turn scopes", async () => {
    const h = makeHarness();
    const threadId = "t-jump-all-scopes";
    const cwd = "/repo-jump-all-scopes";
    const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId));
    const threadKey = scopedThreadKey(threadRef);

    // Pre-populate the host list cache for each scope via reviewEnvironment.diffPreview through the seam.
    const { installReviewHost, goat2DiffPreviewInput, reviewEnvironment } = await import("../../state/review.ts");
    const { appAtomRegistry } = await import("../../../rpc/atomRegistry.ts");
    const stopHost = installReviewHost(h.client);

    const scopes: Array<{
      readonly label: string;
      readonly activate: () => void;
      readonly scope: "uncommitted" | "thread" | "branch" | "turn";
    }> = [
      {
        label: "uncommitted",
        scope: "uncommitted",
        activate: () => {
          useChangesScopeStore.getState().setThreadScope(threadKey, false);
          useDiffPanelStore.getState().selectGitScope(threadRef, "uncommitted");
        },
      },
      {
        label: "thread",
        scope: "thread",
        activate: () => {
          useChangesScopeStore.getState().setThreadScope(threadKey, true);
        },
      },
      {
        label: "branch",
        scope: "branch",
        activate: () => {
          useChangesScopeStore.getState().setThreadScope(threadKey, false);
          useDiffPanelStore.getState().selectGitScope(threadRef, "branch");
        },
      },
      {
        label: "turn",
        scope: "turn",
        activate: () => {
          useChangesScopeStore.getState().setThreadScope(threadKey, false);
          useDiffPanelStore.getState().removeThread(threadRef);
        },
      },
    ];

    try {
      await act(async () => {
        root.render(
          <HostProvider value={{ client: h.client, now: () => new Date(), desktop: false, build: null }}>
            <V1ChangesSurface threadId={threadId} cwd={cwd} visible />
          </HostProvider>,
        );
      });
      await flush();

      let expectedRequestId = 0;
      for (const entry of scopes) {
        act(() => {
          entry.activate();
          useChangesFilterStore.getState().setQuery(threadId, "z-deferred");
        });
        const input = goat2DiffPreviewInput({
          cwd,
          threadId,
          scope: entry.scope,
          ignoreWhitespace: true,
        });
        const atom = reviewEnvironment.diffPreview({
          environmentId: GOAT2_ENVIRONMENT_ID,
          input,
        });
        const unmountAtom = appAtomRegistry.mount(atom);
        const diffReq = [...h.sent].reverse().find((f) => f.type === "vcs_diff" && f.scope === entry.scope);
        expect(diffReq, `expected vcs_diff for ${entry.label}`).toBeDefined();
        if (diffReq?.type === "vcs_diff") {
          await act(async () => {
            h.emit({
              type: "vcs_diff",
              reqId: diffReq.reqId,
              threadId,
              diff: {
                scope: entry.scope,
                state: "ready",
                from: "1".repeat(40),
                to: "2".repeat(40),
                files: FILES,
                totals: { count: 2, additions: 19, deletions: 2 },
                turns: [],
              },
            });
          });
        }
        await flush();

        const jumpChip = container.querySelector<HTMLButtonElement>('[data-changes-file-jump="src/z-deferred.ts"]');
        expect(jumpChip, `chip missing for ${entry.label}`).not.toBeNull();
        await act(async () => {
          jumpChip?.click();
        });
        await flush();

        expectedRequestId += 1;
        const panel = container.querySelector("[data-mock-diff-panel]");
        expect(panel?.getAttribute("data-reveal-path"), `revealPath for ${entry.label}`).toBe("src/z-deferred.ts");
        expect(panel?.getAttribute("data-reveal-id"), `revealId for ${entry.label}`).toBe(String(expectedRequestId));
        unmountAtom();
      }
    } finally {
      stopHost();
    }
  });

  it("bumps DiffPanel workspaceMutationId live on git commit, writeWorkspaceFile, and debounced workspace_changed", async () => {
    vi.useFakeTimers();
    const h = makeHarness();
    setGoat2FilesClient(h.client);
    const threadId = "t-live-invalidation";
    const cwd = "/repo-live-changes-surface";

    await act(async () => {
      root.render(
        <HostProvider value={{ client: h.client, now: () => new Date(), desktop: false, build: null }}>
          <V1ChangesSurface threadId={threadId} cwd={cwd} visible />
        </HostProvider>,
      );
    });
    await flush();

    const mutationOf = () => container.querySelector("[data-mock-diff-panel]")?.getAttribute("data-mutation-id") ?? "";
    const initialMutation = mutationOf();

    // 1. Files tab save bumps revision
    const writePromise = writeWorkspaceFile({ cwd, relativePath: "src/a.ts", contents: "export const a = 2;" });
    const writeFrame = h.sent.find((f) => f.type === "workspace_write_file");
    expect(writeFrame).toBeDefined();
    if (writeFrame?.type === "workspace_write_file") {
      h.emit({
        type: "command_result",
        reqId: writeFrame.reqId,
        ok: true,
        value: { workspaceFileWritten: { relativePath: "src/a.ts", version: "v2", bytes: 19 } },
      } as HostFrame);
    }
    await act(async () => {
      await writePromise;
    });
    await flush();
    const afterSave = mutationOf();
    expect(afterSave).not.toBe(initialMutation);

    // 2. Git commit through forgePort bumps revision
    const forgePort = createHostForgePort(h.client);
    const stopForge = forgePort.subscribe(() => {});
    const statusSub = h.sent.find((f) => f.type === "subscribe_host_status");
    if (statusSub?.type === "subscribe_host_status") {
      h.emit({ type: "host_status", subId: statusSub.subId, forge: true } as HostFrame);
    }
    const commitPromise = forgePort.runGitAction({ cwd, action: "commit", threadId });
    const commitFrame = h.sent.find((f) => f.type === "git_run_action");
    expect(commitFrame).toBeDefined();
    if (commitFrame?.type === "git_run_action") {
      h.emit({
        type: "command_result",
        reqId: commitFrame.reqId,
        ok: true,
        value: {
          gitAction: {
            action: "commit",
            branch: { status: "skipped_not_requested" },
            commit: { status: "created", commitSha: "abc9999", subject: "test commit" },
            push: { status: "skipped_not_requested" },
            pr: { status: "skipped_not_requested" },
          },
        },
      });
    }
    await act(async () => {
      await commitPromise;
    });
    await flush();
    const afterCommit = mutationOf();
    expect(afterCommit).not.toBe(afterSave);
    stopForge();

    // 3. Debounced workspace_changed bumps revision once for a burst
    const wsSub = h.sent.find((f) => f.type === "subscribe_workspace");
    expect(wsSub).toBeDefined();
    if (wsSub?.type === "subscribe_workspace") {
      await act(async () => {
        h.emit({ type: "workspace_changed", subId: wsSub.subId, directories: [""] } as HostFrame);
        h.emit({ type: "workspace_changed", subId: wsSub.subId, directories: [""] } as HostFrame);
        vi.advanceTimersByTime(WORKSPACE_MUTATION_DEBOUNCE_MS);
      });
    }
    await flush();
    const afterWorkspaceChanged = mutationOf();
    expect(afterWorkspaceChanged).not.toBe(afterCommit);
  });
});
