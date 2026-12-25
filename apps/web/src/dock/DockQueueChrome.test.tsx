// @vitest-environment jsdom
import { PROTECTED_SECRET_ARM_DELAY_MS } from "@goat2/client";
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import type { HostClient } from "../host/client.ts";
import { item } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { CommandResult, TurnItem } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { resetKeptRequestDocksForTests } from "./keptDocks.ts";
import type { Goat2OpenRequest } from "./requests.ts";
import { openDefaultComputerUseSettings } from "./DockQueueChrome.tsx";
import { useV1RequestDock, type Goat2ResolveRequest, type V1RequestDock } from "./useRequestDock.tsx";
import { SecretRequestCard } from "../secrets/deferredSecretRequestCard.tsx";
import { DOCK_PANELS } from "./deferredDockPanels.tsx";

// Its chunk loads after the first frame in the app.
beforeAll(() => SecretRequestCard.preload());
beforeAll(async () => { await Promise.all(DOCK_PANELS.map((panel) => panel.preload())); });

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const T = "2026-12-01T12:00:00.000Z";

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  vi.useRealTimers();
  setWebLocaleForTest(null);
  resetKeptRequestDocksForTests();
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
  container?.remove();
  container = null;
});

function setNativeInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  if (setter) setter.call(input, value);
  else input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function mountDock(props: {
  openRequests: ReadonlyArray<Goat2OpenRequest>;
  machine?: { readonly nodeId: string; readonly name?: string };
  requestItems?: Readonly<Record<string, TurnItem>>;
  client?: HostClient | null;
  initialDraft?: string;
}) {
  const resolved: Goat2ResolveRequest[] = [];
  const state: { dock: V1RequestDock | null; draft: string; setDraft: (text: string) => void } = {
    dock: null,
    draft: props.initialDraft ?? "",
    setDraft: () => {},
  };
  const resolveFn = async (body: Goat2ResolveRequest) => {
    resolved.push(body);
    return null;
  };

  function Harness({ openRequests }: { readonly openRequests: ReadonlyArray<Goat2OpenRequest> }) {
    const [draft, setDraft] = useState(props.initialDraft ?? "");
    state.draft = draft;
    state.setDraft = setDraft;
    const dock = useV1RequestDock({
      threadId: "t-1",
      ...(props.machine ? { machine: props.machine } : {}),
      openRequests,
      requestItems: props.requestItems ?? {},
      draft,
      setDraft,
      resolve: resolveFn,
    } as unknown as Parameters<typeof useV1RequestDock>[0]);
    state.dock = dock;
    return (
      <div>
        <div data-testid="drawer">{dock.drawer}</div>
        <div data-testid="primary">{dock.primary}</div>
        <textarea
          data-testid="composer"
          disabled={dock.inputDisabled}
          value={draft}
          onChange={(e) => dock.onInput(e.target.value)}
        />
      </div>
    );
  }

  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  const renderWith = (openRequests: ReadonlyArray<Goat2OpenRequest>) => {
    const tree = props.client ? (
      <HostProvider value={{ client: props.client, now: () => new Date(), desktop: false, build: null }}>
        <Harness openRequests={openRequests} />
      </HostProvider>
    ) : (
      <Harness openRequests={openRequests} />
    );
    act(() => {
      root?.render(tree);
    });
  };
  renderWith(props.openRequests);
  return { state, resolved, container, rerender: renderWith };
}

/** A sensitive handoff's actions stay disabled for the clickjacking arming delay (#5152). */
function armProtectedActions(button: HTMLButtonElement) {
  expect(button.disabled).toBe(true);
  act(() => {
    vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS);
  });
  expect(button.disabled).toBe(false);
}

describe("DockQueueChrome pager expand-all, deferral, and remote machine routing", () => {
  it("toggles between 1/N pager and Show all stack, and supports Not now + typing deferral without stealing focus", async () => {
    const approvalA = item("t-1", "r1", "it-a", T, {
      type: "approval_request",
      requestId: "req-a",
      requestKind: "command",
      prompt: "Run npm test",
      options: [
        { decision: "accept", label: "Approve" },
        { decision: "decline", label: "Decline" },
      ],
    });
    const approvalB = item("t-1", "r1", "it-b", T, {
      type: "approval_request",
      requestId: "req-b",
      requestKind: "command",
      prompt: "Run git status",
      options: [
        { decision: "accept", label: "Approve" },
        { decision: "decline", label: "Decline" },
      ],
    });
    const reqA: Goat2OpenRequest = { requestId: "req-a", runId: "r1", itemId: "it-a", kind: "approval", summary: "Run npm test", at: T };
    const reqB: Goat2OpenRequest = { requestId: "req-b", runId: "r1", itemId: "it-b", kind: "approval", summary: "Run git status", at: T };
    const reqC: Goat2OpenRequest = { requestId: "req-c", runId: "r1", itemId: null, kind: "signin", summary: "Sign in to GitHub", at: T };

    const { state, container: host, rerender } = mountDock({
      openRequests: [reqA, reqB],
      requestItems: { "req-a": approvalA, "req-b": approvalB },
    });

    const toggleBtn = host.querySelector<HTMLButtonElement>("[data-dock-expand-toggle]");
    expect(toggleBtn?.getAttribute("aria-pressed")).toBe("false");
    act(() => toggleBtn?.click());
    expect(host.querySelector("[data-dock-expanded-list]")).not.toBeNull();
    expect(host.querySelectorAll("[data-dock-expanded-item]")).toHaveLength(2);
    expect(host.textContent).toContain("Run npm test");
    expect(host.textContent).toContain("Run git status");

    act(() => host.querySelector<HTMLButtonElement>("[data-dock-expand-toggle]")?.click());
    expect(host.querySelector("[data-dock-expanded-list]")).toBeNull();

    const textarea = host.querySelector<HTMLTextAreaElement>('[data-testid="composer"]')!;
    textarea.focus();
    act(() => {
      state.dock?.onInput("Hold on, run lint instead");
    });
    expect(host.querySelector("[data-dock-deferred-cap]")).not.toBeNull();
    expect(document.activeElement).toBe(textarea);

    act(() => {
      state.dock?.onInput("");
    });
    expect(host.querySelector("[data-dock-deferred-cap]")).toBeNull();

    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer]")?.click());
    expect(host.querySelector("[data-dock-deferred-cap]")).not.toBeNull();
    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer-expand]")?.click());
    expect(host.querySelector("[data-dock-deferred-cap]")).toBeNull();

    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer]")?.click());
    expect(host.querySelector("[data-dock-deferred-cap]")).not.toBeNull();
    rerender([reqA, reqB, reqC]);
    expect(host.querySelector("[data-dock-deferred-cap]")).toBeNull();
  });

  it("forwards explicit machine on remote answerSecretRequest and handoffTakeOver commands", async () => {
    vi.useFakeTimers();
    const answerSecretRequest = vi.fn<HostClient["answerSecretRequest"]>().mockResolvedValue({ ok: true, value: {} } as CommandResult);
    const handoffTakeOver = vi.fn<HostClient["handoffTakeOver"]>().mockResolvedValue({ ok: true, value: {} } as CommandResult);
    const remoteMachine = { nodeId: "peer-remote", name: "Mac Studio" };
    const fakeClient = {
      answerSecretRequest,
      handoffTakeOver,
      setDocumentHidden: () => {},
      getSnapshot: () => ({ state: { cards: {} } }),
    } as unknown as HostClient;

    const secretReq: Goat2OpenRequest = {
      requestId: "sec-remote-1",
      runId: "r1",
      itemId: null,
      kind: "secret",
      summary: "API token",
      secret: {
        kind: "secret",
        label: "OpenAI API key",
        reason: "Needed on remote host",
      },
      at: T,
    };
    const handoffReq: Goat2OpenRequest = {
      requestId: "ho-remote-1",
      runId: "r1",
      itemId: null,
      kind: "handoff",
      summary: "Complete 2FA",
      handoff: {
        target: { kind: "browser", tabId: "tab-1" },
        title: "Complete 2FA",
        location: "Browser",
      },
      at: T,
    };

    const { container: host, rerender } = mountDock({
      openRequests: [secretReq],
      machine: remoteMachine,
      client: fakeClient,
    });

    const input = host.querySelector<HTMLInputElement>("input[type='password'], input");
    expect(input).not.toBeNull();
    // This host cannot seal a value for another machine, so the person first accepts that it can read the value.
    expect(input!.disabled).toBe(true);
    act(() => host.querySelector<HTMLButtonElement>("[data-secret-trust-hub]")!.click());
    act(() => setNativeInputValue(input!, "sk-test-remote"));
    const submitBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.type === "submit",
    );
    expect(submitBtn).toBeDefined();
    await act(async () => {
      submitBtn?.click();
    });
    expect(answerSecretRequest).toHaveBeenCalledWith(
      expect.objectContaining({
        threadId: "t-1",
        requestId: "sec-remote-1",
        machine: remoteMachine,
      }),
    );

    rerender([handoffReq]);
    const takeOverBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => /take over/i.test(b.textContent ?? ""),
    );
    expect(takeOverBtn).toBeDefined();
    armProtectedActions(takeOverBtn!);
    await act(async () => {
      takeOverBtn?.click();
    });
    expect(handoffTakeOver).toHaveBeenCalledWith({
      threadId: "t-1",
      requestId: "ho-remote-1",
      machine: remoteMachine,
    });
  });

  it("surfaces real host errors from handoffTakeOver without swallowing (X-P0-1)", async () => {
    vi.useFakeTimers();
    const handoffTakeOver = vi.fn<HostClient["handoffTakeOver"]>().mockResolvedValue({
      ok: false,
      error: { code: "request_not_found", message: "Handoff request already closed" },
    } as unknown as CommandResult);
    const fakeClient = {
      handoffTakeOver,
      setDocumentHidden: () => {},
      getSnapshot: () => ({ state: { cards: {} } }),
    } as unknown as HostClient;

    const handoffReq: Goat2OpenRequest = {
      requestId: "ho-err-1",
      runId: "r1",
      itemId: null,
      kind: "handoff",
      summary: "Sign in",
      handoff: {
        target: { kind: "browser", tabId: "tab-1" },
        title: "Sign in",
        location: "Browser",
      },
      at: T,
    };

    const { state, container: host } = mountDock({
      openRequests: [handoffReq],
      client: fakeClient,
    });
    const takeOverBtn = host.querySelector<HTMLButtonElement>("[data-handoff-take-over]");
    expect(takeOverBtn).not.toBeNull();
    armProtectedActions(takeOverBtn!);
    await act(async () => {
      takeOverBtn?.click();
    });
    expect(state.dock?.error).toBe("Handoff request already closed");
    expect(host.textContent).toContain("Handoff request already closed");
  });

  it("opens platform-aware Computer Use settings without calling macOS Accessibility on Windows/Linux (C-P2)", () => {
    const openPermissionGuide = vi.fn().mockResolvedValue(true);
    const openSystemSettings = vi.fn().mockResolvedValue(true);
    const navigateFallback = vi.fn();

    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "win32", openPermissionGuide, openSystemSettings },
    });
    openDefaultComputerUseSettings("Accessibility", navigateFallback);
    expect(openPermissionGuide).not.toHaveBeenCalled();
    expect(openSystemSettings).not.toHaveBeenCalled();
    expect(navigateFallback).toHaveBeenCalledTimes(1);

    navigateFallback.mockClear();
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "linux", openPermissionGuide, openSystemSettings },
    });
    openDefaultComputerUseSettings(null, navigateFallback);
    expect(openPermissionGuide).not.toHaveBeenCalled();
    expect(openSystemSettings).not.toHaveBeenCalled();
    expect(navigateFallback).toHaveBeenCalledTimes(1);

    navigateFallback.mockClear();
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin", openPermissionGuide, openSystemSettings },
    });
    openDefaultComputerUseSettings("Screen Recording", navigateFallback);
    expect(openPermissionGuide).toHaveBeenCalledWith("screen-recording");
    expect(navigateFallback).not.toHaveBeenCalled();

    openPermissionGuide.mockClear();
    openDefaultComputerUseSettings("Accessibility, Screen Recording", navigateFallback);
    expect(openPermissionGuide).toHaveBeenCalledWith("accessibility");

    Reflect.deleteProperty(window, "goat2Desktop");
  });

  it("dock and inbox Open Settings ask the helper first and point the guide at the helper, never the main app", async () => {
    const helperPath = "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app";
    const order: string[] = [];
    const requestComputerUsePermission = vi.fn(async () => {
      order.push("prompt");
      return {
        outcome: "requested",
        bundleId: "si.goat.desktop.nightly.computer-use",
        helperPath,
        accessibility: false,
        screenRecording: false,
        otherCopies: [],
      };
    });
    const openPermissionGuide = vi.fn(async (pane: string) => {
      order.push(`guide:${pane}`);
      return true;
    });
    const navigateFallback = vi.fn();
    Object.defineProperty(window, "goat2Desktop", {
      configurable: true,
      value: { platform: "darwin", requestComputerUsePermission, openPermissionGuide },
    });
    openDefaultComputerUseSettings("Accessibility", navigateFallback);
    await vi.waitFor(() => expect(openPermissionGuide).toHaveBeenCalledTimes(1));
    expect(order).toEqual(["prompt", "guide:accessibility"]);
    expect(openPermissionGuide).toHaveBeenCalledWith("accessibility", { bundlePath: helperPath });
    expect(navigateFallback).not.toHaveBeenCalled();

    // A standalone goat2-host has no helper to point at: Settings > Computer use explains why.
    requestComputerUsePermission.mockResolvedValueOnce({ outcome: "no_helper", standaloneHost: true } as never);
    openPermissionGuide.mockClear();
    openDefaultComputerUseSettings("Screen Recording", navigateFallback);
    await vi.waitFor(() => expect(navigateFallback).toHaveBeenCalledTimes(1));
    expect(openPermissionGuide).not.toHaveBeenCalled();
    Reflect.deleteProperty(window, "goat2Desktop");
  });

  it("releases composer ownership on Not now for question, secret, and signin without mutating or submitting hidden requests", async () => {
    const questionItem = item("t-1", "r1", "it-q", T, {
      type: "user_input_request",
      requestId: "req-q",
      questions: [
        { id: "env", header: "Environment", question: "Which region?", options: [], allowCustomAnswer: true },
      ],
    });
    const reqQuestion: Goat2OpenRequest = {
      requestId: "req-q",
      runId: "r1",
      itemId: "it-q",
      kind: "question",
      summary: "Which region?",
      at: T,
    };

    const qMount = mountDock({
      initialDraft: "unsent chat draft",
      openRequests: [reqQuestion],
      requestItems: { "req-q": questionItem },
    });
    expect(qMount.state.dock?.active).toBe("question");
    expect(qMount.state.dock?.primary).not.toBeNull();
    expect(qMount.state.draft).toBe("");

    // Clicking "Not now" folds the question, restores chat draft, and releases placeholder/primary/submit.
    act(() => qMount.container.querySelector<HTMLButtonElement>("[data-dock-defer]")?.click());
    expect(qMount.container.querySelector("[data-dock-deferred-cap]")).not.toBeNull();
    expect(qMount.state.dock?.active).toBeNull();
    expect(qMount.state.dock?.placeholder).toBeNull();
    expect(qMount.state.dock?.primary).toBeNull();
    expect(qMount.state.dock?.inputDisabled).toBe(false);
    expect(qMount.state.draft).toBe("unsent chat draft");

    act(() => qMount.state.dock?.onInput("normal chat message"));
    expect(qMount.state.draft).toBe("normal chat message");
    const shouldSendQuestion = await qMount.state.dock?.submit("normal chat message");
    expect(shouldSendQuestion).toBe(true);
    expect(qMount.resolved).toEqual([]);

    // Unfolding brings back the question with untouched empty custom answer.
    act(() => qMount.container.querySelector<HTMLButtonElement>("[data-dock-defer-expand]")?.click());
    expect(qMount.state.dock?.active).toBe("question");
    expect(qMount.state.draft).toBe("");

    // Cleanly reset for secret + signin checks.
    act(() => root?.unmount());
    root = null;
    container?.remove();
    container = null;

    const reqSecret: Goat2OpenRequest = {
      requestId: "sec-1",
      runId: "r1",
      itemId: null,
      kind: "secret",
      summary: "API token",
      secret: { kind: "secret", label: "Token", reason: "Deploy" },
      at: T,
    };
    const reqSignin: Goat2OpenRequest = {
      requestId: "signin-1",
      runId: "r1",
      itemId: null,
      kind: "signin",
      summary: "Sign in to Codex",
      at: T,
    };
    const sMount = mountDock({ openRequests: [reqSecret] });
    expect(sMount.state.dock?.inputDisabled).toBe(true);
    act(() => sMount.container.querySelector<HTMLButtonElement>("[data-dock-defer]")?.click());
    expect(sMount.state.dock?.inputDisabled).toBe(false);
    expect(sMount.state.dock?.placeholder).toBeNull();
    act(() => sMount.state.dock?.onInput("chat while secret deferred"));
    expect(sMount.state.draft).toBe("chat while secret deferred");
    expect(await sMount.state.dock?.submit("chat while secret deferred")).toBe(true);
    expect(sMount.resolved).toEqual([]);

    // Signin deferred via Not now must NEVER silently call acceptSignin on submit.
    sMount.rerender([reqSignin]);
    expect(sMount.state.dock?.inputDisabled).toBe(true);
    act(() => sMount.container.querySelector<HTMLButtonElement>("[data-dock-defer]")?.click());
    expect(sMount.state.dock?.inputDisabled).toBe(false);
    expect(await sMount.state.dock?.submit("chat while signin deferred")).toBe(true);
    expect(sMount.resolved).toEqual([]);
  });

  it("unfolds typing-deferred approvals on external setDraft('') and does not re-fold older requests after a new arrival resolves", () => {
    const approvalA = item("t-1", "r1", "it-a", T, {
      type: "approval_request",
      requestId: "req-a",
      requestKind: "command",
      prompt: "Run npm test",
      options: [{ decision: "accept", label: "Approve" }, { decision: "decline", label: "Decline" }],
    });
    const approvalB = item("t-1", "r1", "it-b", T, {
      type: "approval_request",
      requestId: "req-b",
      requestKind: "command",
      prompt: "Run git status",
      options: [{ decision: "accept", label: "Approve" }, { decision: "decline", label: "Decline" }],
    });
    const reqA: Goat2OpenRequest = { requestId: "req-a", runId: "r1", itemId: "it-a", kind: "approval", summary: "Run npm test", at: T };
    const reqB: Goat2OpenRequest = { requestId: "req-b", runId: "r1", itemId: "it-b", kind: "approval", summary: "Run git status", at: T };

    const { state, container: host, rerender } = mountDock({
      openRequests: [reqA, reqB],
      requestItems: { "req-a": approvalA, "req-b": approvalB },
    });

    // Typing folds [reqA, reqB]; external setDraft("") (e.g. after host send) must immediately unfold [reqB].
    act(() => state.dock?.onInput("redirect message"));
    expect(host.querySelector("[data-dock-deferred-cap]")).not.toBeNull();
    act(() => state.setDraft(""));
    rerender([reqB]);
    expect(host.querySelector("[data-dock-deferred-cap]")).toBeNull();

    // Defer [reqA] manually -> [reqB] arrives and auto-unfolds -> [reqB] resolves -> [reqA] must stay unfolded.
    rerender([reqA]);
    act(() => host.querySelector<HTMLButtonElement>("[data-dock-defer]")?.click());
    expect(host.querySelector("[data-dock-deferred-cap]")).not.toBeNull();
    rerender([reqA, reqB]);
    expect(host.querySelector("[data-dock-deferred-cap]")).toBeNull();
    rerender([reqA]);
    expect(host.querySelector("[data-dock-deferred-cap]")).toBeNull();
  });
});
