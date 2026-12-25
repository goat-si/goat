// @vitest-environment jsdom
// The Git dialogs: they name what their click does, promise only what the host can write, and keep what a person typed.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { GitStatusResult } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { V1Boundary } from "../V1Boundary.tsx";
import { installForgePort, type ForgePort } from "./forgePort.ts";
import { forgetSentGitDialogText } from "./gitDialogSubmission";
import { keepGitDialogText, readGitDialogText } from "./gitDialogText";
import { V1GitActionsControl } from "./V1GitActionsControl.tsx";
import { __resetNewThreadDraftForTests, beginNewThreadDraft } from "../newThreadDraft.ts";

function baseGitStatus(insertions = 100, deletions = 2): GitStatusResult {
  return {
    isRepo: true,
    refName: "goat2_live_parity",
    isDefaultRef: false,
    hasUpstream: true,
    hasPrimaryRemote: true,
    aheadCount: 1,
    behindCount: 0,
    aheadOfDefaultCount: 1,
    hasWorkingTreeChanges: insertions > 0 || deletions > 0,
    workingTree: {
      rootPath: "/repo",
      files: [{ path: "apps/web/src/App.tsx", insertions, deletions }],
      insertions,
      deletions,
    },
    pr: null,
  };
}

function makePort(getGitStatus: ForgePort["getGitStatus"]): ForgePort {
  return {
    isEnabled: () => true,
    getVersion: () => 1,
    subscribe: () => () => {},
    getGitStatus,
    initGit: async () => { throw new Error("not used"); },
    runGitAction: async (input) => ({
      action: input.action,
      branch: { status: "skipped_not_requested" },
      commit: { status: "created", commitSha: "abc1234", subject: "test" },
      push: { status: "skipped_not_requested" },
      pr: { status: "skipped_not_requested" },
    }),
    getThreadPullRequest: async () => ({ pullRequest: null }),
    getPullRequest: async () => {
      throw new Error("unused");
    },
    subscribePullRequest: () => () => {},
  };
}

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
  installForgePort(null);
  __resetNewThreadDraftForTests();
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("Git dialogs", () => {
  // What the quick action is called for a branch with this status, and the action its dialog sends.
  const COMMIT_ACTIONS = [
    { action: "commit", quick: "Commit", status: { behindCount: 1 }, title: "Commit changes", submit: "Commit", newBranch: "Commit on new branch", help: /Review and confirm your commit/ },
    { action: "commit_push", quick: "Commit & push", status: { pr: { number: 7, title: "Open", url: "https://example.test/7", baseRef: "main", headRef: "goat2_live_parity", state: "open" } }, title: "Commit & push", submit: "Commit & push", newBranch: "Commit & push on new branch", help: /pushed/ },
    { action: "commit_push_pr", quick: "Commit, push & PR", status: {}, title: "Commit, push & PR", submit: "Commit, push & PR", newBranch: "Commit, push & PR on new branch", help: /pushed.*PR is opened/ },
    { action: "commit_push_pr", quick: "Commit, push & MR", status: { sourceControlProvider: { kind: "gitlab", name: "GitLab", baseUrl: "https://gitlab.com" } }, title: "Commit, push & MR", submit: "Commit, push & MR", newBranch: "Commit, push & MR on new branch", help: /pushed.*MR is opened/ },
  ] as const;
  const dialog = () => document.body.querySelector<HTMLElement>('[role="dialog"]');
  const buttonIn = (scope: ParentNode | null, name: string) => [...(scope?.querySelectorAll("button") ?? [])].find((item) => item.textContent?.trim() === name);
  const field = (name: string) => dialog()?.querySelector<HTMLTextAreaElement>(`textarea[aria-label="${name}"]`) ?? null;
  async function type(name: string, value: string) {
    await act(async () => {
      const area = field(name)!;
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(area, value);
      area.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }
  async function show(threadId: string, gitCwd = "/repo") {
    await act(async () => root.render(<V1Boundary><V1GitActionsControl threadId={threadId} gitCwd={gitCwd} displayMode="panel" /></V1Boundary>));
    await flush();
  }
  async function press(scope: ParentNode | null, name: string) {
    const button = buttonIn(scope, name);
    expect(button, name).toBeDefined();
    await act(async () => { button!.click(); });
    await flush();
  }

  it.each(COMMIT_ACTIONS)("names what the commit dialog does for $quick", async ({ action, quick, status, title, submit, newBranch, help }) => {
    const base = makePort(async () => ({ ...baseGitStatus(), ...status }) as GitStatusResult);
    const run = vi.fn(base.runGitAction);
    installForgePort({ ...base, runGitAction: run });
    await show("names-" + quick);
    await press(container, quick);
    expect(dialog()?.querySelector("h2")?.textContent).toBe(title);
    expect(dialog()?.textContent).toMatch(help);
    expect(buttonIn(dialog(), newBranch)).toBeDefined();
    await type("Commit message", "Named");
    if (action === "commit_push_pr") await type("Pull request title", "Named title");
    await press(dialog(), submit);
    expect(run).toHaveBeenCalledWith(expect.objectContaining({ action }), expect.anything());
  });

  it.each([
    { quick: "Commit", status: { ...baseGitStatus(), behindCount: 1 }, needed: "A commit message is needed.", promise: "Leave the message blank to auto-generate one." },
    { quick: "Commit & push", status: { ...baseGitStatus(), pr: { number: 7, title: "Open", url: "https://example.test/7", baseRef: "main", headRef: "goat2_live_parity", state: "open" } }, needed: "A commit message is needed.", promise: "Leave the message blank to auto-generate one." },
    { quick: "Commit, push & PR", status: baseGitStatus(), needed: "A commit message and a title are needed.", promise: "Leave the message blank to auto-generate one." },
    { quick: "Push & create PR", status: baseGitStatus(0, 0), needed: "A title is needed.", promise: "Leave fields blank to auto-generate." },
  ])("promises to write the text of $quick only while the host can, and says what is needed otherwise", async ({ quick, status, needed, promise }) => {
    installForgePort(makePort(async () => status as unknown as GitStatusResult));
    let generation: ((status: { gitTextGeneration?: boolean }) => void) | undefined;
    const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }), watchHostStatus: (callback: typeof generation) => { generation = callback; return () => {}; } } as unknown as HostClient;
    await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="help" gitCwd="/repo" displayMode="panel" /></V1Boundary></HostProvider>));
    await flush();
    await press(container, quick);
    const submit = () => buttonIn(dialog(), quick === "Push & create PR" ? "Create PR" : quick)!;
    expect(dialog()?.textContent).toContain(needed);
    expect(dialog()?.textContent).not.toContain(promise);
    expect(submit().disabled).toBe(true);
    await act(async () => generation?.({ gitTextGeneration: true }));
    expect(dialog()?.textContent).toContain(promise);
    expect(dialog()?.textContent).not.toContain(needed);
    expect(submit().disabled).toBe(false);
  });

  it("keeps the typed message and title through Escape, Cancel, a failure and a closed card, for this thread and repository only", async () => {
    const base = makePort(async () => baseGitStatus());
    const run = vi.fn(base.runGitAction).mockRejectedValueOnce(new Error("remote said no"));
    installForgePort({ ...base, runGitAction: run });
    const typed = () => [field("Commit message")?.value, field("Pull request title")?.value];
    await show("keeps-a");
    await press(container, "Commit, push & PR");
    await type("Commit message", "My message");
    await type("Pull request title", "My title");
    await act(async () => { dialog()!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    await flush();
    expect(field("Commit message")).toBeNull();

    await press(container, "Commit, push & PR");
    expect(typed()).toEqual(["My message", "My title"]);
    await press(dialog(), "Cancel");

    // Another thread, and another repository of this thread, start empty.
    for (const [thread, repo] of [["keeps-b", "/repo"], ["keeps-a", "/other"]] as const) {
      await show(thread, repo);
      await press(container, "Commit, push & PR");
      expect(typed(), thread + repo).toEqual(["", ""]);
      await press(dialog(), "Cancel");
    }

    // The details card closes and opens again.
    await act(async () => root.render(null));
    await show("keeps-a");
    await press(container, "Commit, push & PR");
    expect(typed()).toEqual(["My message", "My title"]);
    await press(dialog(), "Commit, push & PR");
    expect(run).toHaveBeenCalledTimes(1);

    // The first run failed: the text is still there. The second one succeeds and clears it.
    await press(container, "Commit, push & PR");
    expect(typed()).toEqual(["My message", "My title"]);
    await press(dialog(), "Commit, push & PR");
    expect(run).toHaveBeenCalledTimes(2);
    expect(run).toHaveBeenLastCalledWith(expect.objectContaining({ commitMessage: "My message", prTitle: "My title" }), expect.anything());
    await act(async () => root.render(null));
    await show("keeps-a");
    await press(container, "Commit, push & PR");
    expect(typed()).toEqual(["", ""]);
  });

  it("keeps a typed message when the quick action commits with one the host wrote", async () => {
    const base = makePort(async () => ({ ...baseGitStatus(), behindCount: 1 }) as GitStatusResult);
    const run = vi.fn(base.runGitAction);
    installForgePort({ ...base, runGitAction: run });
    let generation: ((status: { gitTextGeneration?: boolean }) => void) | undefined;
    const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }), watchHostStatus: (callback: typeof generation) => { generation = callback; return () => {}; } } as unknown as HostClient;
    /** The details card opens (again), on a host that writes messages itself or does not. */
    const card = async (writes: boolean) => {
      await act(async () => root.render(null));
      await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="generated" gitCwd="/repo" displayMode="panel" /></V1Boundary></HostProvider>));
      await flush();
      await act(async () => generation?.({ gitTextGeneration: writes }));
    };
    await card(false);
    await press(container, "Commit");
    await type("Commit message", "Typed for later");
    await press(dialog(), "Cancel");
    await card(true);
    await press(container, "Commit");
    expect(run).toHaveBeenCalledTimes(1);
    expect(run.mock.calls[0]![0]).not.toHaveProperty("commitMessage");
    await card(false);
    await press(container, "Commit");
    expect(field("Commit message")?.value).toBe("Typed for later");
    // Sent now, so it is used.
    await press(dialog(), "Commit");
    expect(run).toHaveBeenLastCalledWith(expect.objectContaining({ commitMessage: "Typed for later" }), expect.anything());
    await card(false);
    await press(container, "Commit");
    expect(field("Commit message")?.value).toBe("");
  });

  it("forgets a description only when exactly that one was sent", () => {
    const kept = { message: "Message", title: "Title", body: "    example" };
    const sent = { action: "commit_push_pr", commitMessage: "Message", prTitle: "Title" } as const;
    keepGitDialogText(null, "exact", kept);
    forgetSentGitDialogText(null, "exact", { ...sent, prBody: "example" });
    expect(readGitDialogText(null, "exact")).toEqual({ message: "", title: "", body: kept.body });
    forgetSentGitDialogText(null, "exact", { ...sent, prBody: kept.body });
    expect(readGitDialogText(null, "exact")).toEqual({ message: "", title: "", body: "" });
  });

  it("starts the excluded files fresh when the dialog opens again", async () => {
    const files = ["a.ts", "b.ts"].map((path) => ({ path, insertions: 1, deletions: 0 }));
    const base = makePort(async () => ({ ...baseGitStatus(), behindCount: 1, workingTree: { rootPath: "/repo", files, insertions: 2, deletions: 0 } }));
    const run = vi.fn(base.runGitAction);
    installForgePort({ ...base, runGitAction: run });
    await show("files");
    await press(container, "Commit");
    await type("Commit message", "Only a");
    await press(dialog(), "Edit");
    await act(async () => { dialog()!.querySelector<HTMLElement>('[aria-label="Include b.ts"]')!.click(); });
    expect(dialog()?.textContent).toContain("Excluded");
    await press(dialog(), "Cancel");
    await press(container, "Commit");
    expect(field("Commit message")?.value).toBe("Only a");
    expect(dialog()?.textContent).not.toContain("Excluded");
    await press(dialog(), "Commit");
    expect(run.mock.calls[0]?.[0]).not.toHaveProperty("filePaths");
  });

  it("keeps a new thread's text for that draft only", async () => {
    installForgePort(makePort(async () => ({ ...baseGitStatus(), behindCount: 1 })));
    const draft = async () => {
      await act(async () => root.render(<V1Boundary><V1GitActionsControl activeThreadRef={{ threadId: "goat2-new-thread" }} draftId="goat2-new-thread" gitCwd="/repo" displayMode="panel" /></V1Boundary>));
      await flush();
      await press(container, "Commit");
    };
    await draft();
    await type("Commit message", "From the draft");
    await press(dialog(), "Cancel");
    await draft();
    expect(field("Commit message")?.value).toBe("From the draft");
    await press(dialog(), "Cancel");
    await act(async () => beginNewThreadDraft({ intent: "explicit", machine: null }));
    await draft();
    expect(field("Commit message")?.value).toBe("");
  });

  it("never sends a kept title or description that its dialog does not show", async () => {
    let status: GitStatusResult = { ...baseGitStatus(0, 0) };
    const base = makePort(async () => status);
    const run = vi.fn(base.runGitAction);
    installForgePort({ ...base, runGitAction: run });
    // Without text generation the title is asked for; with it the commit dialog of a base-choosing host hides it.
    let generation: ((status: { gitTextGeneration?: boolean }) => void) | undefined;
    const client = { setDocumentHidden: () => {}, getSnapshot: () => ({ state: { cards: {} } }), watchHostStatus: (callback: typeof generation) => { generation = callback; return () => {}; } } as unknown as HostClient;
    const render = async () => {
      await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><V1Boundary><V1GitActionsControl threadId="hidden" gitCwd="/repo" displayMode="panel" /></V1Boundary></HostProvider>));
      await flush();
    };
    await render();
    await press(container, "Push & create PR");
    await type("Pull request title", "Typed title");
    await type("Pull request description", "Typed description");
    await press(dialog(), "Cancel");
    await press(container, "Push & create PR");
    expect([field("Pull request title")?.value, field("Pull request description")?.value]).toEqual(["Typed title", "Typed description"]);
    await press(dialog(), "Cancel");

    status = { ...baseGitStatus() };
    await act(async () => root.render(null));
    await render();
    await press(container, "Commit, push & PR");
    await type("Commit message", "With a visible description");
    expect(field("Pull request description")?.value).toBe("Typed description");
    await act(async () => generation?.({ gitTextGeneration: true }));
    expect(field("Pull request title")).toBeNull();
    await press(dialog(), "Commit, push & PR");
    const sent = run.mock.calls.at(-1)?.[0];
    expect(sent).not.toHaveProperty("prTitle");
    expect(sent).toMatchObject({ prBody: "Typed description" });
  });
});
