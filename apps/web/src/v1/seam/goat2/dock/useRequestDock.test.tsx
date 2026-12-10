// @vitest-environment jsdom
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost, item } from "../../../../host/fakeHost.ts";
import { HostProvider } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import type { CommandResult, TurnItem } from "../../../../host/wire.ts";
import { setWebLocaleForTest } from "../../../../i18n/index.ts";
import {
  useV1RequestDock,
  type Goat2ResolveRequest,
  type V1RequestDock,
} from "./useRequestDock.tsx";
import { resetKeptRequestDocksForTests } from "./keptDocks.ts";
import type { Goat2OpenRequest } from "./requests.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const T = "2026-12-01T12:00:00.000Z";

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  setWebLocaleForTest(null);
  resetKeptRequestDocksForTests();
  if (root) {
    act(() => root?.unmount());
    root = null;
  }
  container?.remove();
  container = null;
});

interface HarnessState {
  dock: V1RequestDock | null;
  draft: string;
}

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
  const resolved: Goat2ResolveRequest[] = [];
  const state: HarnessState = { dock: null, draft: props.initialDraft ?? "" };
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
      ...(props.onImplementPlanInNewThread
        ? { onImplementPlanInNewThread: props.onImplementPlanInNewThread }
        : {}),
      ...(props.onOpenComputerUseSettings
        ? { onOpenComputerUseSettings: props.onOpenComputerUseSettings }
        : {}),
      ...(props.onCheckComputerUsePermissions
        ? { onCheckComputerUsePermissions: props.onCheckComputerUsePermissions }
        : {}),
    });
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
      <HostProvider value={{ client: props.client, now: () => new Date(), desktop: props.desktop ?? false, build: null }}>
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

describe("useV1RequestDock", () => {
  it("renders a sign-in confirmation drawer, opens safe https links, sends accept with no answers, and preserves composer draft", async () => {
    const { state, resolved, container: host } = mountDock({
      initialDraft: "unsent user message",
      openRequests: [
        {
          requestId: "signin:1",
          runId: null,
          itemId: null,
          kind: "signin",
          summary: "Sign in to Codex",
          context: "Complete sign-in at https://auth.example.com/device and then continue.",
          at: T,
        },
      ],
    });

    expect(state.dock?.active).toBe("question");
    expect(state.dock?.inputDisabled).toBe(true);
    expect(state.draft).toBe("unsent user message");

    // Sign-in drawer never collects raw secrets into resolve_request.
    expect(host.querySelector("[data-signin-secret-input]")).toBeNull();
    const link = host.querySelector<HTMLAnchorElement>("[data-signin-open-url]");
    expect(link?.getAttribute("href")).toBe("https://auth.example.com/device");

    const acceptBtn = host.querySelector<HTMLButtonElement>("[data-signin-accept]");
    expect(acceptBtn).not.toBeNull();
    expect(acceptBtn?.disabled).toBe(false);

    await act(async () => {
      acceptBtn?.click();
    });
    expect(resolved).toEqual([{ requestId: "signin:1", outcome: "accept" }]);
    expect("answers" in (resolved[0] ?? {})).toBe(false);
    expect(state.draft).toBe("unsent user message");
  });

  it("cancels a sign-in request cleanly with outcome cancel", async () => {
    const { resolved, container: host } = mountDock({
      openRequests: [
        {
          requestId: "signin:cancel",
          runId: null,
          itemId: null,
          kind: "signin",
          summary: "Sign in to Codex",
          at: T,
        },
      ],
    });
    const cancelBtn = host.querySelector<HTMLButtonElement>("[data-signin-cancel]");
    expect(cancelBtn).not.toBeNull();

    await act(async () => {
      cancelBtn?.click();
    });
    expect(resolved).toEqual([{ requestId: "signin:cancel", outcome: "cancel" }]);
  });

  it("handles approval actions and decline-on-send redirect", async () => {
    const approvalItem = item("t-1", "r1", "it-a", T, {
      type: "approval_request",
      requestId: "req-a",
      requestKind: "command",
      prompt: "rm -rf build",
      options: [
        { decision: "accept", label: "Approve" },
        { decision: "decline", label: "Decline" },
      ],
    });
    const { state, resolved } = mountDock({
      initialDraft: "Use clean instead",
      openRequests: [
        { requestId: "req-a", runId: "r1", itemId: "it-a", kind: "approval", summary: "Run command?", at: T },
      ],
      requestItems: { "req-a": approvalItem },
    });

    expect(state.dock?.active).toBe("approval");
    let shouldSendMessage = false;
    await act(async () => {
      shouldSendMessage = (await state.dock?.submit("Use clean instead")) ?? false;
    });
    expect(shouldSendMessage).toBe(true);
    expect(resolved).toEqual([{ requestId: "req-a", outcome: "decline" }]);
  });

  it("handles free-text question, choice-only decision, and resend flows", async () => {
    const questionItem = item("t-1", "r1", "it-q", T, {
      type: "user_input_request",
      requestId: "req-q",
      questions: [
        { id: "notes", header: "Notes", question: "Any extra context?", options: [], allowCustomAnswer: true },
      ],
    });
    const qMount = mountDock({
      openRequests: [
        { requestId: "req-q", runId: "r1", itemId: "it-q", kind: "question", summary: "Any extra context?", at: T },
      ],
      requestItems: { "req-q": questionItem },
    });
    act(() => {
      qMount.state.dock?.onInput("Ship after QA");
    });
    await act(async () => {
      await qMount.state.dock?.submit();
    });
    expect(qMount.resolved).toEqual([
      { requestId: "req-q", outcome: "answered", answers: { notes: "Ship after QA" } },
    ]);

    act(() => root?.unmount());
    root = null;
    container?.remove();
    container = null;

    const dMount = mountDock({
      openRequests: [
        {
          requestId: "dec-1",
          runId: null,
          itemId: null,
          kind: "decision",
          summary: "Merge now?",
          requiredProfile: "owner",
          options: [
            { id: "merge", label: "Merge", consequence: "Lands immediately" },
            { id: "hold", label: "Hold", consequence: "Waits" },
          ],
        },
      ],
    });
    expect(dMount.state.dock?.inputDisabled).toBe(true);
    const mergeBtn = Array.from(dMount.container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Merge"),
    );
    expect(mergeBtn).toBeDefined();
    act(() => {
      mergeBtn?.click();
    });
    await act(async () => {
      await dMount.state.dock?.submit();
    });
    expect(dMount.resolved).toEqual([{ requestId: "dec-1", outcome: "decided", optionId: "merge" }]);

    act(() => root?.unmount());
    root = null;
    container?.remove();
    container = null;

    const rMount = mountDock({
      openRequests: [
        {
          requestId: "resend:1",
          runId: "r1",
          itemId: null,
          kind: "resend",
          summary: "Message not confirmed",
          at: T,
        },
      ],
    });
    const dropBtn = Array.from(rMount.container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Drop"),
    );
    act(() => {
      dropBtn?.click();
    });
    await act(async () => {
      await rMount.state.dock?.submit();
    });
    expect(rMount.resolved).toEqual([{ requestId: "resend:1", outcome: "dropped" }]);
  });

  // Lane goat2_decision_free_text: v1's question form takes "Or write your own answer" (DecisionUserInputForm.tsx:108-129
  // @916b5ccc1b2); a decision does too once the host takes typed answers (host_status decisionFreeText).
  it("lets the person answer a decision in their own words only when the host takes typed answers", async () => {
    const decision: Goat2OpenRequest = {
      requestId: "dec-2",
      runId: null,
      itemId: null,
      kind: "decision",
      summary: "Merge now?",
      requiredProfile: "owner",
      options: [
        { id: "merge", label: "Merge", consequence: "Lands immediately" },
        { id: "hold", label: "Hold", consequence: "Waits" },
      ],
    };
    const composer = (c: HTMLElement) => c.querySelector<HTMLTextAreaElement>('[data-testid="composer"]');
    const unmount = () => {
      act(() => root?.unmount());
      root = null;
      container?.remove();
      container = null;
    };

    // An older host: the decision stays choice-only, as before.
    const older = mountDock({ openRequests: [decision] });
    expect(composer(older.container)?.disabled).toBe(true);
    expect(older.state.dock?.placeholder).toBe("Choose an option above");
    unmount();

    // The host takes typed answers: the composer is the answer box, the options stay.
    const typed = mountDock({ openRequests: [decision], decisionFreeText: true });
    expect(composer(typed.container)?.disabled).toBe(false);
    expect(typed.state.dock?.placeholder).toBe("Type your own answer, or leave this blank to use the selected option");
    const labels = Array.from(typed.container.querySelectorAll("button")).map((b) => b.textContent ?? "");
    expect(labels.some((l) => l.includes("Merge"))).toBe(true);
    expect(labels.some((l) => l.includes("Hold"))).toBe(true);
    // Blank words send nothing.
    act(() => typed.state.dock?.onInput("   "));
    await act(async () => {
      await typed.state.dock?.submit();
    });
    expect(typed.resolved).toEqual([]);
    act(() => typed.state.dock?.onInput("  Merge after the release branch is cut  "));
    expect(composer(typed.container)?.value).toBe("  Merge after the release branch is cut  ");
    await act(async () => {
      await typed.state.dock?.submit();
    });
    expect(typed.resolved).toEqual([
      { requestId: "dec-2", outcome: "answered", text: "Merge after the release branch is cut" },
    ]);
    unmount();

    // Typed words that equal an option id are still the person's words, never that option.
    const sameAsId = mountDock({ openRequests: [decision], decisionFreeText: true });
    act(() => sameAsId.state.dock?.onInput("hold"));
    await act(async () => {
      await sameAsId.state.dock?.submit();
    });
    expect(sameAsId.resolved).toEqual([{ requestId: "dec-2", outcome: "answered", text: "hold" }]);
    unmount();

    // A picked option still goes back as the option.
    const picked = mountDock({ openRequests: [decision], decisionFreeText: true });
    const hold = Array.from(picked.container.querySelectorAll("button")).find((b) => b.textContent?.includes("Hold"));
    act(() => {
      hold?.click();
    });
    await act(async () => {
      await picked.state.dock?.submit();
    });
    expect(picked.resolved).toEqual([{ requestId: "dec-2", outcome: "decided", optionId: "hold" }]);
  });


  it("keeps the primary action enabled for a recovered custom-text question", async () => {
    const questionItem = item("t-1", "r1", "it-restarted", T, {
      type: "user_input_request",
      requestId: "req-restarted",
      questions: [
        { id: "notes", header: "Notes", question: "Any extra context?", options: [], allowCustomAnswer: true },
      ],
    });
    const mount = mountDock({
      openRequests: [
        {
          requestId: "req-restarted",
          runId: "r1",
          itemId: "it-restarted",
          kind: "question",
          summary: "Any extra context?",
          responseMode: "message",
          resumedAfterRestart: true,
          at: T,
        },
      ],
      requestItems: { "req-restarted": questionItem },
    });
    act(() => mount.state.dock?.onInput("Ship after QA"));
    const submit = Array.from(
      mount.container.querySelectorAll<HTMLButtonElement>('button[type="submit"]'),
    ).find((button) => button.textContent?.includes("Submit"));
    expect(submit).toBeDefined();
    expect(submit?.disabled).toBe(false);
    await act(async () => submit?.click());
    expect(mount.resolved).toEqual([
      { requestId: "req-restarted", outcome: "answered", answers: { notes: "Ship after QA" } },
    ]);
  });

  it("accepts optional onInterrupt and isRunning props without error", () => {
    const onInterrupt = vi.fn();
    const questionItem = item("t-1", "r1", "it-q", T, {
      type: "user_input_request",
      requestId: "req-q",
      questions: [
        { id: "notes", header: "Notes", question: "Any extra context?", options: [], allowCustomAnswer: true },
      ],
    });
    const { state } = mountDock({
      openRequests: [
        { requestId: "req-q", runId: "r1", itemId: "it-q", kind: "question", summary: "Any extra context?", at: T },
      ],
      requestItems: { "req-q": questionItem },
      isRunning: true,
      onInterrupt,
    });
    expect(state.dock?.primary).not.toBeNull();
  });

  it("renders a masked secret form in the composer dock, submits and declines via answerSecretRequest, resets state across queued requests, and preserves composer draft", async () => {
    const answerSecretRequest = vi.fn().mockResolvedValue({
      type: "command_result",
      reqId: "r-sec",
      ok: true,
    } satisfies CommandResult);
    const mockClient = {
      answerSecretRequest,
      command: vi.fn(),
      getSnapshot: () => ({ state: { cards: {} }, connection: "open" }),
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    const secretRequest: Goat2OpenRequest = {
      requestId: "sec-dock-1",
      runId: "r1",
      itemId: null,
      kind: "secret",
      summary: "Need deploy token",
      at: T,
      secret: {
        kind: "secret",
        label: "Deploy Token",
        reason: "Used for release upload",
      },
    };
    const secondSecretRequest: Goat2OpenRequest = {
      requestId: "sec-dock-2",
      runId: "r1",
      itemId: null,
      kind: "secret",
      summary: "Need signing key",
      at: T,
      secret: {
        kind: "secret",
        label: "Signing Key",
        reason: "Used to sign bundle",
      },
    };

    const { state, resolved, container: host, rerender } = mountDock({
      initialDraft: "keep my unsent message",
      openRequests: [secretRequest, secondSecretRequest],
      client: mockClient,
    });

    expect(state.dock?.active).toBe("question");
    expect(state.dock?.inputDisabled).toBe(true);
    expect(state.draft).toBe("keep my unsent message");
    expect(host.querySelector("[data-chat-composer-secret-drawer]")).not.toBeNull();

    const secretInput = host.querySelector<HTMLInputElement>('[data-secret-request-card] input');
    expect(secretInput?.type).toBe("password");

    act(() => {
      if (secretInput) setNativeInputValue(secretInput, "tok-secret-999");
    });
    // Composer draft must stay completely untouched by secret typing.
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
    // Secret value must NEVER travel through resolve_request.
    expect(resolved).toEqual([]);
    expect(state.draft).toBe("keep my unsent message");

    // When the first secret closes and the second queued secret becomes active, its card must mount
    // fresh with an empty masked input (keyed by requestId, never stuck in "Saved securely").
    rerender([secondSecretRequest]);
    const secondInput = host.querySelector<HTMLInputElement>('[data-secret-request-card] input');
    expect(secondInput).not.toBeNull();
    expect(secondInput?.value).toBe("");
    expect(host.textContent).toContain("Signing Key");
    expect(host.textContent).not.toContain("Saved securely");

    // Declining sends answer_secret_request { type: "decline" } (never resolve_request cancel).
    const declineBtn = [...host.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Decline",
    );
    await act(async () => {
      declineBtn?.click();
    });
    expect(answerSecretRequest).toHaveBeenLastCalledWith({
      threadId: "t-1",
      requestId: "sec-dock-2",
      answer: { type: "decline" },
    });
    expect(resolved).toEqual([]);
  });

  it("renders a handoff card in the composer dock with Take over, Mark complete, and Dismiss while preserving draft", async () => {
    const handoffTakeOver = vi.fn().mockResolvedValue({
      type: "command_result",
      reqId: "r-ho",
      ok: true,
    } satisfies CommandResult);
    const mockClient = {
      handoffTakeOver,
      command: vi.fn(),
      getSnapshot: () => ({ state: { cards: {} }, connection: "open" }),
      setDocumentHidden: () => {},
    } as unknown as HostClient;

    const handoffRequest: Goat2OpenRequest = {
      requestId: "ho-dock-1",
      runId: "r1",
      itemId: null,
      kind: "handoff",
      summary: "Sign in to staging",
      at: T,
      handoff: {
        target: { kind: "browser", tabId: "tab-42" },
        title: "Finish sign-in in browser",
        location: "The agent's browser tab",
      },
    };

    const { state, resolved, container: host } = mountDock({
      initialDraft: "draft stays safe",
      openRequests: [handoffRequest],
      client: mockClient,
    });

    expect(state.dock?.active).toBe("question");
    expect(state.dock?.inputDisabled).toBe(true);
    expect(state.draft).toBe("draft stays safe");
    expect(host.querySelector("[data-chat-composer-handoff-drawer]")).not.toBeNull();
    expect(host.textContent).toContain("Finish sign-in in browser");
    expect(host.textContent).toContain("The agent's browser tab");

    const takeOverBtn = host.querySelector<HTMLButtonElement>("[data-handoff-take-over]");
    expect(takeOverBtn).not.toBeNull();

    await act(async () => {
      takeOverBtn?.click();
    });
    expect(handoffTakeOver).toHaveBeenCalledWith({ threadId: "t-1", requestId: "ho-dock-1" });
    expect(resolved).toEqual([]);

    const completeBtn = [...host.querySelectorAll("button")].find(
      (b) => b.textContent?.trim() === "Mark complete",
    );
    await act(async () => {
      completeBtn?.click();
    });
    expect(resolved).toEqual([{ requestId: "ho-dock-1", outcome: "accept" }]);
    expect(state.draft).toBe("draft stays safe");
  });

  it("docks a phone authentication wait with Resume, Take over and Stop", async () => {
    const handoffTakeOver = vi.fn().mockResolvedValue({
      type: "command_result",
      reqId: "r-ph",
      ok: true,
    } satisfies CommandResult);
    const mockClient = {
      handoffTakeOver,
      command: vi.fn(),
      getSnapshot: () => ({ state: { cards: {} }, connection: "open" }),
      setDocumentHidden: () => {},
    } as unknown as HostClient;
    const phoneRequest = (requestId: string): Goat2OpenRequest => ({
      requestId,
      runId: null,
      itemId: null,
      kind: "handoff",
      summary: "Unlock with Face ID to open Settings",
      context: "Unlock with Face ID to open Settings",
      at: T,
      handoff: {
        target: { kind: "phone", deviceId: "00008110-001A2B3C4D5E" },
        title: "Unlock Jun's iPhone for the agent",
        location: "Face ID, Touch ID or passcode on Jun's iPhone",
      },
    });
    const buttonNamed = (root: HTMLElement, name: string) =>
      [...root.querySelectorAll("button")].find((b) => b.textContent?.trim() === name);

    const { resolved, container: host } = mountDock({ openRequests: [phoneRequest("phauth_1")], client: mockClient });
    const drawer = host.querySelector<HTMLElement>("[data-chat-composer-handoff-drawer]");
    expect(drawer).not.toBeNull();
    expect(host.textContent).toContain("Unlock Jun's iPhone for the agent");
    expect(host.textContent).toContain("Face ID, Touch ID or passcode on Jun's iPhone");
    expect(host.textContent).toContain("Unlock with Face ID to open Settings");
    expect(host.textContent).toContain("Phone unlock");
    expect(buttonNamed(host, "Mark complete")).toBeUndefined();
    expect(buttonNamed(host, "Dismiss")).toBeUndefined();

    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-handoff-take-over]")?.click();
    });
    expect(handoffTakeOver).toHaveBeenCalledWith({ threadId: "t-1", requestId: "phauth_1" });

    await act(async () => {
      buttonNamed(host, "Resume")?.click();
    });
    expect(resolved).toEqual([{ requestId: "phauth_1", outcome: "accept" }]);

    const second = mountDock({ openRequests: [phoneRequest("phauth_2")], client: mockClient });
    await act(async () => {
      buttonNamed(second.container, "Stop")?.click();
    });
    expect(second.resolved).toEqual([{ requestId: "phauth_2", outcome: "cancel" }]);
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
              nextStep:
                nextPermissionsState === "ready"
                  ? null
                  : "Helper did not answer. Try again.",
              panes: {
                accessibility: { name: "Accessibility", url: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility" },
                screenRecording: { name: "Screen Recording", url: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture" },
              },
              checkedAt: Date.now(),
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
        openRequests: [
          {
            requestId: "cua_perm_1",
            runId: "r1",
            itemId: null,
            kind: "approval",
            summary: "Helper did not answer the readiness check.",
            at: T,
          },
        ],
      });

      const checkAgainBtn = host.querySelector<HTMLButtonElement>(
        'button[data-cua-permission-action="check_again"]',
      );
      expect(checkAgainBtn).not.toBeNull();
      expect(host.querySelector('button[data-cua-permission-action="open_settings"]')).toBeNull();

      // First check: helper is still unreachable -> does not open settings or resolve request.
      await act(async () => {
        checkAgainBtn?.click();
        await Promise.resolve();
      });
      expect(commandSpy).toHaveBeenCalledWith({ type: "computer_use_permissions" });
      expect(onOpenSettings).not.toHaveBeenCalled();
      expect(resolved).toEqual([]);
      expect(state.dock?.error).toContain("Helper did not answer");

      // Second check: helper answers ready -> automatically resolves waiting request with accept.
      nextPermissionsState = "ready";
      await act(async () => {
        checkAgainBtn?.click();
        await Promise.resolve();
      });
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
      openRequests: [
        {
          requestId: "cua_perm_unreachable",
          runId: "r1",
          itemId: null,
          kind: "approval",
          summary: "Helper did not respond; readiness check timed out.",
          at: T,
        },
      ],
    });

    const checkBtn = unreachable.container.querySelector<HTMLButtonElement>(
      'button[data-cua-permission-action="check_again"]',
    );
    expect(checkBtn).not.toBeNull();
    await act(async () => {
      checkBtn?.click();
      await Promise.resolve();
    });
    expect(onCheckAgain).toHaveBeenCalledTimes(1);
    expect(onOpenSettings).not.toHaveBeenCalled();

    act(() => root?.unmount());
    root = null;
    container?.remove();
    container = null;

    // Missing macOS permissions (helper reachable) still shows Open settings.
    const missing = mountDock({
      onOpenComputerUseSettings: onOpenSettings,
      onCheckComputerUsePermissions: onCheckAgain,
      openRequests: [
        {
          requestId: "cua_perm_missing",
          runId: "r1",
          itemId: null,
          kind: "approval",
          summary: "Grant Accessibility and Screen Recording to continue.",
          at: T,
        },
      ],
    });
    const openBtn = missing.container.querySelector<HTMLButtonElement>(
      'button[data-cua-permission-action="open_settings"]',
    );
    expect(openBtn).not.toBeNull();
    expect(missing.container.querySelector('button[data-cua-permission-action="check_again"]')).toBeNull();
    act(() => {
      openBtn?.click();
    });
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });

  it("orders mixed requests by priority, pages via buttons and keyboard with EN/KO labels, and keeps selection stable when items resolve", () => {
    const approvalItem = item("t-1", "r1", "it-ap", T, {
      type: "approval_request",
      requestId: "req-ap",
      requestKind: "command",
      prompt: "npm run deploy",
      options: [
        { decision: "accept", label: "Approve" },
        { decision: "decline", label: "Decline" },
      ],
    });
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
    const reqDecision: Goat2OpenRequest = {
      requestId: "req-dec",
      runId: null,
      itemId: null,
      kind: "decision",
      summary: "Ship today?",
      options: [
        { id: "yes", label: "Ship", consequence: "Releases now" },
        { id: "no", label: "Wait", consequence: "Holds release" },
      ],
      at: T,
    };
    const reqHandoff: Goat2OpenRequest = {
      requestId: "req-ho",
      runId: "r1",
      itemId: null,
      kind: "handoff",
      summary: "Complete SSO",
      at: T,
      handoff: { target: { kind: "browser", tabId: "tab-1" }, title: "Complete SSO", location: "Browser" },
    };
    const reqSecret: Goat2OpenRequest = {
      requestId: "req-sec",
      runId: "r1",
      itemId: null,
      kind: "secret",
      summary: "Need token",
      at: T,
      secret: { kind: "secret", label: "Release Token", reason: "Needed for deploy" },
    };
    const reqApproval: Goat2OpenRequest = {
      requestId: "req-ap",
      runId: "r1",
      itemId: "it-ap",
      kind: "approval",
      summary: "Run deploy?",
      at: T,
    };

    // Intentionally pass in reverse-priority order: question, decision, handoff, secret, approval.
    const { container: host, rerender } = mountDock({
      openRequests: [reqQuestion, reqDecision, reqHandoff, reqSecret, reqApproval],
      requestItems: { "req-ap": approvalItem, "req-q": questionItem },
    });

    const label = () => host.querySelector("[data-dock-pager-label]")?.textContent ?? "";
    const prevBtn = () => host.querySelector<HTMLButtonElement>("[data-dock-pager-prev]");
    const nextBtn = () => host.querySelector<HTMLButtonElement>("[data-dock-pager-next]");
    const pager = () => host.querySelector<HTMLElement>("[data-dock-pager]");

    // Priority order: Approval (1) -> Secret (2) -> Handoff (3) -> Decision (4) -> Question (5).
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

    // Keyboard ArrowRight / End / Home / ArrowLeft on pager.
    act(() => {
      pager()?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    });
    expect(label()).toBe("4 of 5 · Decision");

    act(() => {
      pager()?.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }));
    });
    expect(label()).toBe("5 of 5 · Question");
    expect(nextBtn()?.disabled).toBe(true);

    act(() => {
      pager()?.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true, cancelable: true }));
    });
    expect(label()).toBe("1 of 5 · Approval");
    expect(prevBtn()?.disabled).toBe(true);

    // Korean locale renders "{total}개 중 {index} · {type}".
    act(() => setWebLocaleForTest("ko"));
    expect(label()).toBe("5개 중 1 · 승인");
    act(() => nextBtn()?.click());
    expect(label()).toBe("5개 중 2 · 보안 정보");
    act(() => setWebLocaleForTest("en"));

    // Selection stability: currently pinned to Secret (#2). When Approval (#1) resolves, Secret stays selected (now 1 of 4).
    rerender([reqQuestion, reqDecision, reqHandoff, reqSecret]);
    expect(label()).toBe("1 of 4 · Secret");
    expect(host.querySelector("[data-chat-composer-secret-drawer]")).not.toBeNull();

    // When the pinned Secret itself resolves, selection advances cleanly to Handoff (the immediate next item).
    rerender([reqQuestion, reqDecision, reqHandoff]);
    expect(label()).toBe("1 of 3 · Handoff");
    expect(host.querySelector("[data-chat-composer-handoff-drawer]")).not.toBeNull();

    // When only 1 request remains, pager bar disappears cleanly.
    rerender([reqQuestion]);
    expect(host.querySelector("[data-dock-pager]")).toBeNull();
    expect(host.textContent).toContain("Which region?");
  });

  it("renders clickable Allow / Disallow buttons for item-less computer_use.request Approval and sends host-valid outcomes", async () => {
    const cuaRequest = (requestId: string): Goat2OpenRequest => ({
      requestId,
      runId: null,
      itemId: null,
      kind: "approval",
      summary: "Allow computer use for com.apple.calculator: Open Calculator and compute 2+2",
      context: "Requested computer use for apps: com.apple.calculator.\nPurpose: Open Calculator and compute 2+2",
      at: T,
    });

    const { state, resolved, container: host, rerender } = mountDock({
      openRequests: [cuaRequest("req_calc_allow")],
    });

    expect(state.dock?.active).toBe("approval");
    expect(state.dock?.primary).toBeNull();
    expect(state.dock?.placeholder ?? "").not.toContain("Choose an option above");
    expect(host.textContent).not.toContain("Submit answer");
    expect(host.textContent).toContain("Allow GOAT to use com.apple.calculator on your computer?");

    const allowOnceBtn = host.querySelector<HTMLButtonElement>('button[data-cua-action="allow_once"]');
    const alwaysAllowBtn = host.querySelector<HTMLButtonElement>('button[data-cua-action="always_allow"]');
    const denyBtn = host.querySelector<HTMLButtonElement>('button[data-cua-action="deny"]');
    expect(allowOnceBtn).not.toBeNull();
    expect(alwaysAllowBtn).not.toBeNull();
    expect(denyBtn).not.toBeNull();
    expect(allowOnceBtn?.disabled).toBe(false);
    expect(alwaysAllowBtn?.disabled).toBe(false);
    expect(denyBtn?.disabled).toBe(false);

    await act(async () => {
      allowOnceBtn?.click();
    });
    expect(resolved).toEqual([{ requestId: "req_calc_allow", outcome: "accept" }]);

    resolved.length = 0;
    rerender([cuaRequest("req_calc_session")]);
    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[data-cua-action="always_allow"]')?.click();
    });
    expect(resolved).toEqual([{ requestId: "req_calc_session", outcome: "acceptForSession" }]);

    resolved.length = 0;
    rerender([cuaRequest("req_calc_deny")]);
    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[data-cua-action="deny"]')?.click();
    });
    expect(resolved).toEqual([{ requestId: "req_calc_deny", outcome: "decline" }]);
  });

  it("renders Approve / Decline for empty-options approvals and keeps Code Mode (goat_run) single-call only", async () => {
    const emptyOptsItem = item("t-1", "r1", "it-empty", T, {
      type: "approval_request",
      requestId: "req-empty",
      requestKind: "permission",
      prompt: "Allow file export?",
      options: [],
    });

    const { resolved, container: host, rerender } = mountDock({
      openRequests: [
        { requestId: "req-empty", runId: "r1", itemId: "it-empty", kind: "approval", summary: "Allow file export?", at: T },
      ],
      requestItems: { "req-empty": emptyOptsItem },
    });

    const approveBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === "Approve",
    );
    const declineBtn = [...host.querySelectorAll<HTMLButtonElement>("button")].find(
      (b) => b.textContent?.trim() === "Decline",
    );
    expect(approveBtn).toBeDefined();
    expect(declineBtn).toBeDefined();
    await act(async () => {
      approveBtn?.click();
    });
    expect(resolved).toEqual([{ requestId: "req-empty", outcome: "accept" }]);

    // Code Mode (goat_run) CUA approval must offer only Allow once + Deny (never Always allow).
    resolved.length = 0;
    rerender([
      {
        requestId: "req_code_cua",
        runId: null,
        itemId: null,
        kind: "approval",
        summary: "Allow computer use for com.apple.calculator: Scripted step",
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
        at: T,
      },
    ]);
    expect(host.querySelector('button[data-cua-action="allow_once"]')).not.toBeNull();
    expect(host.querySelector('button[data-cua-action="deny"]')).not.toBeNull();
    expect(host.querySelector('button[data-cua-action="always_allow"]')).toBeNull();

    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[data-cua-action="deny"]')?.click();
    });
    expect(resolved).toEqual([{ requestId: "req_code_cua", outcome: "decline" }]);
  });
});
