// @vitest-environment jsdom
import { PROTECTED_SECRET_ARM_DELAY_MS } from "@goat2/client";
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { CommandResult, TurnItem } from "../host/wire.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { useV1RequestDock, type Goat2ResolveRequest, type V1RequestDock } from "./useRequestDock.tsx";
import { resetKeptRequestDocksForTests } from "./keptDocks.ts";
import type { Goat2OpenRequest } from "./requests.ts";
import { SecretRequestCard } from "../secrets/deferredSecretRequestCard.tsx";
import { DOCK_PANELS } from "./deferredDockPanels.tsx";

beforeAll(
  () => Promise.all([SecretRequestCard.preload(), ...DOCK_PANELS.map((panel) => panel.preload())]),
  30_000,
);

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const T = "2026-12-01T12:00:00.000Z";
const OK_RESULT = (reqId: string): CommandResult => ({ type: "command_result", reqId, ok: true });

let root: Root | null = null;
let container: HTMLDivElement | null = null;

function unmountDock() {
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
  container?.remove();
  container = null;
}

afterEach(() => {
  vi.useRealTimers();
  setWebLocaleForTest(null);
  resetKeptRequestDocksForTests();
  unmountDock();
});

const makeReq = (
  requestId: string,
  kind: Goat2OpenRequest["kind"],
  summary: string,
  extra: Partial<Goat2OpenRequest> = {},
): Goat2OpenRequest => ({ requestId, runId: null, itemId: null, kind, summary, at: T, ...extra });

const makeQuestionItem = (requestId: string, itemId: string, question = "Any extra context?", id = "notes", header = "Notes") =>
  item("t-1", "r1", itemId, T, {
    type: "user_input_request",
    requestId,
    questions: [{ id, header, question, options: [], allowCustomAnswer: true }],
  });

const makeApprovalItem = (
  requestId: string,
  itemId: string,
  prompt: string,
  options: Array<{ decision: string; label: string }> = [
    { decision: "accept", label: "Approve" },
    { decision: "decline", label: "Decline" },
  ],
  requestKind = "command",
) => item("t-1", "r1", itemId, T, { type: "approval_request", requestId, requestKind, prompt, options });

const makeMockClient = (extra: Record<string, unknown> = {}) =>
  ({
    command: vi.fn(),
    getSnapshot: () => ({ state: { cards: {} }, connection: "open" }),
    setDocumentHidden: () => {},
    ...extra,
  }) as unknown as HostClient;

const findButtonByText = (host: HTMLElement, text: string, exact = false) =>
  Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((b) =>
    exact ? b.textContent?.trim() === text : b.textContent?.includes(text),
  );

const submitPrimary = (host: HTMLElement) =>
  act(async () => {
    host.querySelector<HTMLButtonElement>('[data-testid="primary"] button[type="submit"]')?.click();
  });

function setNativeInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  if (setter) setter.call(input, value);
  else input.value = value;
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function mountDock(props: {
  openRequests: ReadonlyArray<Goat2OpenRequest>;
  requestItems?: Readonly<Record<string, TurnItem>>;
  initialDraft?: string;
  resolve?: (body: Goat2ResolveRequest) => Promise<string | null>;
  isRunning?: boolean;
  onInterrupt?: () => void;
  onImplementPlanInNewThread?: () => void;
  client?: HostClient | null;
  onOpenComputerUseSettings?: () => void;
  onCheckComputerUsePermissions?: () => void | Promise<unknown>;
  desktop?: boolean;
  decisionFreeText?: boolean;
}) {
  unmountDock();
  const resolved: Goat2ResolveRequest[] = [];
  const state: { dock: V1RequestDock | null; draft: string } = { dock: null, draft: props.initialDraft ?? "" };
  const resolveFn =
    props.resolve ??
    (async (body: Goat2ResolveRequest) => {
      resolved.push(body);
      return null;
    });

  function Harness({ openRequests }: { readonly openRequests: ReadonlyArray<Goat2OpenRequest> }) {
    const [draft, setDraft] = useState(props.initialDraft ?? "");
    state.draft = draft;
    const dock = useV1RequestDock({
      threadId: "t-1",
      openRequests,
      requestItems: props.requestItems ?? {},
      draft,
      setDraft,
      resolve: resolveFn,
      ...(props.isRunning !== undefined ? { isRunning: props.isRunning } : {}),
      ...(props.decisionFreeText !== undefined ? { decisionFreeText: props.decisionFreeText } : {}),
      ...(props.onInterrupt ? { onInterrupt: props.onInterrupt } : {}),
      ...(props.onImplementPlanInNewThread ? { onImplementPlanInNewThread: props.onImplementPlanInNewThread } : {}),
      ...(props.onOpenComputerUseSettings ? { onOpenComputerUseSettings: props.onOpenComputerUseSettings } : {}),
      ...(props.onCheckComputerUsePermissions ? { onCheckComputerUsePermissions: props.onCheckComputerUsePermissions } : {}),
    });
    state.dock = dock;
    return (
      <div>
        <div data-testid="drawer">{dock.drawer}</div>
        <div data-testid="primary">{dock.primary}</div>
        <textarea data-testid="composer" disabled={dock.inputDisabled} value={draft} onChange={(e) => dock.onInput(e.target.value)} />
      </div>
    );
  }

  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  const renderWith = (openRequests: ReadonlyArray<Goat2OpenRequest>) => {
    const tree = props.client ? (
      <HostProvider value={{ client: props.client, now: () => new Date(T), desktop: props.desktop ?? false, build: null }}>
        <Harness openRequests={openRequests} />
      </HostProvider>
    ) : (
      <Harness openRequests={openRequests} />
    );
    act(() => { root?.render(tree); });
  };
  renderWith(props.openRequests);
  return { state, resolved, container, rerender: renderWith };
}

function armProtectedActions(button: HTMLButtonElement) {
  expect(button.disabled).toBe(true);
  act(() => { vi.advanceTimersByTime(PROTECTED_SECRET_ARM_DELAY_MS); });
  expect(button.disabled).toBe(false);
}

describe("useV1RequestDock", () => {
  it("leaves the composer unlocked for a usage limit", () => {
    const { state, container: host } = mountDock({ openRequests: [makeReq("usage_limit:1:r1", "usage_limit", "Rate limited")] });
    expect(state.dock?.active).toBeNull();
    expect(state.dock?.inputDisabled).toBe(false);
    expect(state.dock?.placeholder).toBeNull();
    expect(host.textContent).not.toContain("Submit answer");
  });

  it("renders a sign-in confirmation drawer, opens safe https links, sends accept with no answers, and preserves composer draft", async () => {
    const { state, resolved, container: host } = mountDock({
      initialDraft: "unsent user message",
      openRequests: [
        makeReq("signin:1", "signin", "Sign in to Codex", {
          context: "Complete sign-in at https://auth.example.com/device and then continue.",
        }),
      ],
    });

    expect(state.dock?.active).toBe("question");
    expect(state.dock?.inputDisabled).toBe(true);
    expect(state.draft).toBe("unsent user message");
    expect(host.querySelector("[data-signin-secret-input]")).toBeNull();
    expect(host.querySelector<HTMLAnchorElement>("[data-signin-open-url]")?.getAttribute("href")).toBe(
      "https://auth.example.com/device",
    );

    const acceptBtn = host.querySelector<HTMLButtonElement>("[data-signin-accept]");
    expect(acceptBtn).not.toBeNull();
    expect(acceptBtn?.disabled).toBe(false);
    await act(async () => { acceptBtn?.click(); });
    expect(resolved).toEqual([{ requestId: "signin:1", outcome: "accept" }]);
    expect("answers" in (resolved[0] ?? {})).toBe(false);
    expect(state.draft).toBe("unsent user message");
  });

  it("cancels a sign-in request cleanly with outcome cancel", async () => {
    const { resolved, container: host } = mountDock({ openRequests: [makeReq("signin:cancel", "signin", "Sign in to Codex")] });
    const cancelBtn = host.querySelector<HTMLButtonElement>("[data-signin-cancel]");
    expect(cancelBtn).not.toBeNull();
    await act(async () => { cancelBtn?.click(); });
    expect(resolved).toEqual([{ requestId: "signin:cancel", outcome: "cancel" }]);
  });

  it("handles approval actions and decline-on-send redirect", async () => {
    const { state, resolved } = mountDock({
      initialDraft: "Use clean instead",
      openRequests: [makeReq("req-a", "approval", "Run command?", { runId: "r1", itemId: "it-a" })],
      requestItems: { "req-a": makeApprovalItem("req-a", "it-a", "rm -rf build") },
    });

    expect(state.dock?.active).toBe("approval");
    let shouldSendMessage = false;
    await act(async () => { shouldSendMessage = (await state.dock?.submit("Use clean instead")) ?? false; });
    expect(shouldSendMessage).toBe(true);
    expect(resolved).toEqual([{ requestId: "req-a", outcome: "decline" }]);
  });

  it("handles free-text question, choice-only decision, and resend flows", async () => {
    const qMount = mountDock({
      openRequests: [makeReq("req-q", "question", "Any extra context?", { runId: "r1", itemId: "it-q" })],
      requestItems: { "req-q": makeQuestionItem("req-q", "it-q") },
    });
    act(() => { qMount.state.dock?.onInput("Ship after QA"); });
    await act(async () => { await qMount.state.dock?.submit(); });
    expect(qMount.resolved).toEqual([{ requestId: "req-q", outcome: "answered", answers: { notes: "Ship after QA" } }]);

    const dMount = mountDock({
      openRequests: [
        makeReq("dec-1", "decision", "Merge now?", {
          requiredProfile: "owner",
          options: [
            { id: "merge", label: "Merge", consequence: "Lands immediately" },
            { id: "hold", label: "Hold", consequence: "Waits" },
          ],
        }),
      ],
    });
    expect(dMount.state.dock?.inputDisabled).toBe(true);
    const mergeBtn = findButtonByText(dMount.container, "Merge");
    expect(mergeBtn).toBeDefined();
    act(() => { mergeBtn?.click(); });
    await submitPrimary(dMount.container);
    expect(dMount.resolved).toEqual([{ requestId: "dec-1", outcome: "decided", optionId: "merge" }]);

    const rMount = mountDock({ openRequests: [makeReq("resend:1", "resend", "Message not confirmed", { runId: "r1" })] });
    act(() => { findButtonByText(rMount.container, "Drop")?.click(); });
    await submitPrimary(rMount.container);
    expect(rMount.resolved).toEqual([{ requestId: "resend:1", outcome: "dropped" }]);
  });

  it("lets the person answer a decision in their own words only when the host takes typed answers", async () => {
    const decision = makeReq("dec-2", "decision", "Merge now?", {
      requiredProfile: "owner",
      options: [
        { id: "merge", label: "Merge", consequence: "Lands immediately" },
        { id: "hold", label: "Hold", consequence: "Waits" },
      ],
    });
    const composer = (c: HTMLElement) => c.querySelector<HTMLTextAreaElement>('[data-testid="composer"]');

    const older = mountDock({ openRequests: [decision] });
    expect(composer(older.container)?.disabled).toBe(true);
    expect(older.state.dock?.placeholder).toBe("Choose an option above");

    const typed = mountDock({ openRequests: [decision], decisionFreeText: true });
    expect(composer(typed.container)?.disabled).toBe(false);
    expect(typed.state.dock?.placeholder).toBe("Type your own answer, or leave this blank to use the selected option");
    const labels = Array.from(typed.container.querySelectorAll("button")).map((b) => b.textContent ?? "");
    expect(labels.some((l) => l.includes("Merge"))).toBe(true);
    expect(labels.some((l) => l.includes("Hold"))).toBe(true);
    act(() => typed.state.dock?.onInput("   "));
    await act(async () => { await typed.state.dock?.submit(); });
    expect(typed.resolved).toEqual([]);
    act(() => typed.state.dock?.onInput("  Merge after the release branch is cut  "));
    expect(composer(typed.container)?.value).toBe("  Merge after the release branch is cut  ");
    await act(async () => { await typed.state.dock?.submit(); });
    expect(typed.resolved).toEqual([{ requestId: "dec-2", outcome: "answered", text: "Merge after the release branch is cut" }]);

    // Typed words matching an option id stay free-text answers.
    const sameAsId = mountDock({ openRequests: [decision], decisionFreeText: true });
    act(() => sameAsId.state.dock?.onInput("hold"));
    await act(async () => { await sameAsId.state.dock?.submit(); });
    expect(sameAsId.resolved).toEqual([{ requestId: "dec-2", outcome: "answered", text: "hold" }]);

    // Picking an option still resolves as decided.
    const picked = mountDock({ openRequests: [decision], decisionFreeText: true });
    act(() => { findButtonByText(picked.container, "Hold")?.click(); });
    await submitPrimary(picked.container);
    expect(picked.resolved).toEqual([{ requestId: "dec-2", outcome: "decided", optionId: "hold" }]);
  });

  it("keeps the primary action enabled for a recovered custom-text question", async () => {
    const mount = mountDock({
      openRequests: [
        makeReq("req-restarted", "question", "Any extra context?", {
          runId: "r1",
          itemId: "it-restarted",
          responseMode: "message",
          resumedAfterRestart: true,
        }),
      ],
      requestItems: { "req-restarted": makeQuestionItem("req-restarted", "it-restarted") },
    });
    act(() => mount.state.dock?.onInput("Ship after QA"));
    const submit = Array.from(mount.container.querySelectorAll<HTMLButtonElement>('button[type="submit"]')).find((b) =>
      b.textContent?.includes("Submit"),
    );
    expect(submit).toBeDefined();
    expect(submit?.disabled).toBe(false);
    await act(async () => submit?.click());
    expect(mount.resolved).toEqual([{ requestId: "req-restarted", outcome: "answered", answers: { notes: "Ship after QA" } }]);
  });

  it("accepts optional onInterrupt and isRunning props without error", () => {
    const { state } = mountDock({
      openRequests: [makeReq("req-q", "question", "Any extra context?", { runId: "r1", itemId: "it-q" })],
      requestItems: { "req-q": makeQuestionItem("req-q", "it-q") },
      isRunning: true,
      onInterrupt: vi.fn(),
    });
    expect(state.dock?.primary).not.toBeNull();
  });

  it("renders a masked secret form in the composer dock, submits and declines via answerSecretRequest, resets state across queued requests, and preserves composer draft", async () => {
    const answerSecretRequest = vi.fn().mockResolvedValue(OK_RESULT("r-sec"));
    const secretRequest = makeReq("sec-dock-1", "secret", "Need deploy token", {
      runId: "r1",
      secret: { kind: "secret", label: "Deploy Token", reason: "Used for release upload" },
    });
    const secondSecretRequest = makeReq("sec-dock-2", "secret", "Need signing key", {
      runId: "r1",
      secret: { kind: "secret", label: "Signing Key", reason: "Used to sign bundle" },
    });

    const { state, resolved, container: host, rerender } = mountDock({
      initialDraft: "keep my unsent message",
      openRequests: [secretRequest, secondSecretRequest],
      client: makeMockClient({ answerSecretRequest }),
    });

    expect(state.dock?.active).toBe("question");
    expect(state.dock?.inputDisabled).toBe(true);
    expect(state.draft).toBe("keep my unsent message");
    expect(host.querySelector("[data-chat-composer-secret-drawer]")).not.toBeNull();

    const secretInput = host.querySelector<HTMLInputElement>("[data-secret-request-card] input");
    expect(secretInput?.type).toBe("password");
    act(() => { if (secretInput) setNativeInputValue(secretInput, "tok-secret-999"); });
    expect(state.draft).toBe("keep my unsent message");

    await act(async () => {
      host.querySelector<HTMLFormElement>("[data-secret-request-card]")?.dispatchEvent(
        new Event("submit", { bubbles: true, cancelable: true }),
      );
    });
    expect(answerSecretRequest).toHaveBeenCalledWith({
      threadId: "t-1",
      requestId: "sec-dock-1",
      answer: { type: "save", secret: "tok-secret-999" },
    });
    expect(resolved).toEqual([]);
    expect(state.draft).toBe("keep my unsent message");

    // Second queued secret mounts fresh with empty input.
    rerender([secondSecretRequest]);
    const secondInput = host.querySelector<HTMLInputElement>("[data-secret-request-card] input");
    expect(secondInput).not.toBeNull();
    expect(secondInput?.value).toBe("");
    expect(host.textContent).toContain("Signing Key");
    expect(host.textContent).not.toContain("Saved securely");

    await act(async () => { findButtonByText(host, "Decline", true)?.click(); });
    expect(answerSecretRequest).toHaveBeenLastCalledWith({
      threadId: "t-1",
      requestId: "sec-dock-2",
      answer: { type: "decline" },
    });
    expect(resolved).toEqual([]);
  });

  it("renders a handoff card in the composer dock with Take over, Mark complete, and Dismiss while preserving draft", async () => {
    vi.useFakeTimers();
    const handoffTakeOver = vi.fn().mockResolvedValue(OK_RESULT("r-ho"));
    const { state, resolved, container: host } = mountDock({
      initialDraft: "draft stays safe",
      openRequests: [
        makeReq("ho-dock-1", "handoff", "Sign in to staging", {
          runId: "r1",
          handoff: { target: { kind: "browser", tabId: "tab-42" }, title: "Finish sign-in in browser", location: "The agent's browser tab" },
        }),
      ],
      client: makeMockClient({ handoffTakeOver }),
    });

    expect(state.dock?.active).toBe("question");
    expect(state.dock?.inputDisabled).toBe(true);
    expect(state.draft).toBe("draft stays safe");
    expect(host.querySelector("[data-chat-composer-handoff-drawer]")).not.toBeNull();
    expect(host.textContent).toContain("Finish sign-in in browser");
    expect(host.textContent).toContain("The agent's browser tab");

    const takeOverBtn = host.querySelector<HTMLButtonElement>("[data-handoff-take-over]");
    expect(takeOverBtn).not.toBeNull();
    armProtectedActions(takeOverBtn!);
    await act(async () => { takeOverBtn?.click(); });
    expect(handoffTakeOver).toHaveBeenCalledWith({ threadId: "t-1", requestId: "ho-dock-1" });
    expect(resolved).toEqual([]);

    await act(async () => { findButtonByText(host, "Mark complete", true)?.click(); });
    expect(resolved).toEqual([{ requestId: "ho-dock-1", outcome: "accept" }]);
    expect(state.draft).toBe("draft stays safe");
  });

  it("wires Check again on Helper did not answer to re-check computer_use_permissions without misrouting to Open settings", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    const onOpenSettings = vi.fn();

    let nextPermissionsState: "helper_unreachable" | "ready" = "helper_unreachable";
    const commandSpy = vi.spyOn(client, "command").mockImplementation(async (body) => {
      if (body.type === "computer_use_permissions") {
        return {
          type: "command_result",
          reqId: "req-perms",
          ok: true,
          value: {
            computerUsePermissions: {
              platform: "macos",
              state: nextPermissionsState,
              accessibility: nextPermissionsState === "ready" ? "granted" : "unknown",
              screenRecording: nextPermissionsState === "ready" ? "granted" : "unknown",
              nextStep: nextPermissionsState === "ready" ? null : "Helper did not answer. Try again.",
              panes: {
                accessibility: { name: "Accessibility", url: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility" },
                screenRecording: { name: "Screen Recording", url: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture" },
              },
              checkedAt: 1_700_000_000_000,
            },
          },
        };
      }
      return { type: "command_result", reqId: "req-other", ok: true, value: {} };
    });

    try {
      const { state, resolved, container: host } = mountDock({
        client,
        desktop: true,
        onOpenComputerUseSettings: onOpenSettings,
        openRequests: [makeReq("cua_perm_1", "approval", "Helper did not answer the readiness check.", { runId: "r1" })],
      });

      const checkAgainBtn = host.querySelector<HTMLButtonElement>('button[data-cua-permission-action="check_again"]');
      expect(checkAgainBtn).not.toBeNull();
      expect(host.querySelector('button[data-cua-permission-action="open_settings"]')).toBeNull();

      await act(async () => { checkAgainBtn?.click(); await Promise.resolve(); });
      expect(commandSpy).toHaveBeenCalledWith({ type: "computer_use_permissions" });
      expect(onOpenSettings).not.toHaveBeenCalled();
      expect(resolved).toEqual([]);
      expect(state.dock?.error).toContain("Helper did not answer");

      nextPermissionsState = "ready";
      await act(async () => { checkAgainBtn?.click(); await Promise.resolve(); });
      expect(commandSpy).toHaveBeenCalledTimes(2);
      expect(onOpenSettings).not.toHaveBeenCalled();
      expect(resolved).toEqual([{ requestId: "cua_perm_1", outcome: "accept" }]);
    } finally {
      client.close();
    }
  });

  it("invokes custom onCheckComputerUsePermissions on Helper did not answer while keeping Open settings for missing permissions", async () => {
    const onOpenSettings = vi.fn();
    const onCheckAgain = vi.fn();

    const unreachable = mountDock({
      onOpenComputerUseSettings: onOpenSettings,
      onCheckComputerUsePermissions: onCheckAgain,
      openRequests: [makeReq("cua_perm_unreachable", "approval", "Helper did not respond; readiness check timed out.", { runId: "r1" })],
    });
    const checkBtn = unreachable.container.querySelector<HTMLButtonElement>('button[data-cua-permission-action="check_again"]');
    expect(checkBtn).not.toBeNull();
    await act(async () => { checkBtn?.click(); await Promise.resolve(); });
    expect(onCheckAgain).toHaveBeenCalledTimes(1);
    expect(onOpenSettings).not.toHaveBeenCalled();

    const missing = mountDock({
      onOpenComputerUseSettings: onOpenSettings,
      onCheckComputerUsePermissions: onCheckAgain,
      openRequests: [makeReq("cua_perm_missing", "approval", "Grant Accessibility and Screen Recording to continue.", { runId: "r1" })],
    });
    const openBtn = missing.container.querySelector<HTMLButtonElement>('button[data-cua-permission-action="open_settings"]');
    expect(openBtn).not.toBeNull();
    expect(missing.container.querySelector('button[data-cua-permission-action="check_again"]')).toBeNull();
    act(() => { openBtn?.click(); });
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });

  it("orders mixed requests by priority, pages via buttons and keyboard with EN/KO labels, and keeps selection stable when items resolve", () => {
    const reqQuestion = makeReq("req-q", "question", "Which region?", { runId: "r1", itemId: "it-q" });
    const reqDecision = makeReq("req-dec", "decision", "Ship today?", {
      options: [
        { id: "yes", label: "Ship", consequence: "Releases now" },
        { id: "no", label: "Wait", consequence: "Holds release" },
      ],
    });
    const reqHandoff = makeReq("req-ho", "handoff", "Complete SSO", {
      runId: "r1",
      handoff: { target: { kind: "browser", tabId: "tab-1" }, title: "Complete SSO", location: "Browser" },
    });
    const reqSecret = makeReq("req-sec", "secret", "Need token", {
      runId: "r1",
      secret: { kind: "secret", label: "Release Token", reason: "Needed for deploy" },
    });
    const reqApproval = makeReq("req-ap", "approval", "Run deploy?", { runId: "r1", itemId: "it-ap" });

    // Pass in reverse-priority order: question, decision, handoff, secret, approval.
    const { container: host, rerender } = mountDock({
      openRequests: [reqQuestion, reqDecision, reqHandoff, reqSecret, reqApproval],
      requestItems: {
        "req-ap": makeApprovalItem("req-ap", "it-ap", "npm run deploy"),
        "req-q": makeQuestionItem("req-q", "it-q", "Which region?", "env", "Environment"),
      },
    });

    const label = () => host.querySelector("[data-dock-pager-label]")?.textContent ?? "";
    const prevBtn = () => host.querySelector<HTMLButtonElement>("[data-dock-pager-prev]");
    const nextBtn = () => host.querySelector<HTMLButtonElement>("[data-dock-pager-next]");
    const pressPager = (key: string) =>
      act(() => {
        host.querySelector<HTMLElement>("[data-dock-pager]")?.dispatchEvent(
          new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }),
        );
      });

    expect(label()).toBe("1 of 5 · Approval");
    expect(prevBtn()?.disabled).toBe(true);
    expect(nextBtn()?.disabled).toBe(false);

    act(() => nextBtn()?.click());
    expect(label()).toBe("2 of 5 · Secret");
    expect(host.querySelector("[data-chat-composer-secret-drawer]")).not.toBeNull();
    expect(prevBtn()?.disabled).toBe(false);

    act(() => nextBtn()?.click());
    expect(label()).toBe("3 of 5 · Handoff");
    expect(host.querySelector("[data-chat-composer-handoff-drawer]")).not.toBeNull();

    pressPager("ArrowRight");
    expect(label()).toBe("4 of 5 · Decision");
    pressPager("End");
    expect(label()).toBe("5 of 5 · Question");
    expect(nextBtn()?.disabled).toBe(true);
    pressPager("Home");
    expect(label()).toBe("1 of 5 · Approval");
    expect(prevBtn()?.disabled).toBe(true);

    act(() => setWebLocaleForTest("ko"));
    expect(label()).toBe("5개 중 1 · 승인");
    act(() => nextBtn()?.click());
    expect(label()).toBe("5개 중 2 · 보안 정보");
    act(() => setWebLocaleForTest("en"));

    // Selection stability when Approval resolves, then Secret resolves, then down to 1 request.
    rerender([reqQuestion, reqDecision, reqHandoff, reqSecret]);
    expect(label()).toBe("1 of 4 · Secret");
    expect(host.querySelector("[data-chat-composer-secret-drawer]")).not.toBeNull();

    rerender([reqQuestion, reqDecision, reqHandoff]);
    expect(label()).toBe("1 of 3 · Handoff");
    expect(host.querySelector("[data-chat-composer-handoff-drawer]")).not.toBeNull();

    rerender([reqQuestion]);
    expect(host.querySelector("[data-dock-pager]")).toBeNull();
    expect(host.textContent).toContain("Which region?");
  });

  it("renders clickable Allow / Disallow buttons for item-less computer_use.request Approval and sends host-valid outcomes", async () => {
    const cuaRequest = (requestId: string) =>
      makeReq(requestId, "approval", "Allow computer use for com.apple.calculator: Open Calculator and compute 2+2", {
        context: "Requested computer use for apps: com.apple.calculator.\nPurpose: Open Calculator and compute 2+2",
      });

    const { state, resolved, container: host, rerender } = mountDock({ openRequests: [cuaRequest("req_calc_allow")] });

    expect(state.dock?.active).toBe("approval");
    expect(state.dock?.primary).toBeNull();
    expect(state.dock?.placeholder ?? "").not.toContain("Choose an option above");
    expect(host.textContent).not.toContain("Submit answer");
    expect(host.textContent).toContain("Allow GOAT to use com.apple.calculator on your computer?");

    for (const action of ["allow_once", "always_allow", "deny"]) {
      const btn = host.querySelector<HTMLButtonElement>(`button[data-cua-action="${action}"]`);
      expect(btn).not.toBeNull();
      expect(btn?.disabled).toBe(false);
    }

    for (const [requestId, action, outcome] of [
      ["req_calc_allow", "allow_once", "accept"],
      ["req_calc_session", "always_allow", "acceptForSession"],
      ["req_calc_deny", "deny", "decline"],
    ] as const) {
      resolved.length = 0;
      if (requestId !== "req_calc_allow") rerender([cuaRequest(requestId)]);
      await act(async () => { host.querySelector<HTMLButtonElement>(`button[data-cua-action="${action}"]`)?.click(); });
      expect(resolved).toEqual([{ requestId, outcome }]);
    }
  });

  it("renders Approve / Decline for empty-options approvals and keeps Code Mode (goat_run) single-call only", async () => {
    const { resolved, container: host, rerender } = mountDock({
      openRequests: [makeReq("req-empty", "approval", "Allow file export?", { runId: "r1", itemId: "it-empty" })],
      requestItems: { "req-empty": makeApprovalItem("req-empty", "it-empty", "Allow file export?", [], "permission") },
    });

    const approveBtn = findButtonByText(host, "Approve", true);
    const declineBtn = findButtonByText(host, "Decline", true);
    expect(approveBtn).toBeDefined();
    expect(declineBtn).toBeDefined();
    await act(async () => { approveBtn?.click(); });
    expect(resolved).toEqual([{ requestId: "req-empty", outcome: "accept" }]);

    // Code Mode (goat_run) CUA approval offers only Allow once + Deny (never Always allow).
    resolved.length = 0;
    rerender([
      makeReq("req_code_cua", "approval", "Allow computer use for com.apple.calculator: Scripted step", {
        context: "Requested computer use for apps: com.apple.calculator.\nPurpose: Scripted step",
        codeCellApproval: {
          cellId: "cell-1",
          lineageId: "lin-1",
          blockedStep: 1,
          blockedPath: "computer_use.request",
          blockedLine: 2,
          blockedArgsSummary: '{"apps":["com.apple.calculator"]}',
          scriptBlobId: "blob-1",
        },
      }),
    ]);
    expect(host.querySelector('button[data-cua-action="allow_once"]')).not.toBeNull();
    expect(host.querySelector('button[data-cua-action="deny"]')).not.toBeNull();
    expect(host.querySelector('button[data-cua-action="always_allow"]')).toBeNull();

    await act(async () => { host.querySelector<HTMLButtonElement>('button[data-cua-action="deny"]')?.click(); });
    expect(resolved).toEqual([{ requestId: "req_code_cua", outcome: "decline" }]);
  });
});
