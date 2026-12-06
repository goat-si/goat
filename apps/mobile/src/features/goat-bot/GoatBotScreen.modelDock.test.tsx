// S5c-C2 (PRD v3 §2.4 B1-B3) on the phone: the inline dock above the message box and the caption under replies,
// driven by the S5c-C1b facts of the chat's thread (a refused run held behind its resend request, actualExecution).
// Red-first: written before GoatBotScreen mounted the dock.
import "./goatBotScreenTestHarness";
import type { GoatBotRow } from "@goat/client-runtime/goatBot";
import type { BotProfile } from "@goat/contracts";
import { act } from "react";
import { beforeEach, expect, it, vi } from "vite-plus/test";

vi.mock("./useGoatBotSettingsSheet", () => ({ useGoatBotSettingsSheet: () => undefined }));

import { composer, navigation, render, screenSession, setupComposer, setupTaskNavigation, typeInto } from "./goatBotScreenTestHarness";
import { GoatBotScreen } from "./GoatBotScreen";

// The shared harness stubs the screen's policy hook; this suite drives the real one with its reads mocked below.
vi.hoisted(() => {
  (globalThis as { __goatBotRealModelPolicy?: boolean }).__goatBotRealModelPolicy = true;
});
const policy = vi.hoisted(() => ({
  supported: true as boolean | null,
  lines: [] as ReadonlyArray<object>,
  backups: [] as ReadonlyArray<unknown>,
  locale: "en-US",
  replyOverride: vi.fn(async (_input: unknown) => ({ ok: true })),
  resend: vi.fn(async (_threadId: string, _requestId: string) => ({ ok: true })),
}));
vi.mock("./useMobileBotModelPolicy", async () => {
  const { policyThreadFacts } = await import("@goat/client-runtime/goat2/bot-model-policy");
  return {
    useMobileBotModelPolicy: () => ({ supported: policy.supported, facts: policyThreadFacts(policy.lines), replyOverride: policy.replyOverride, resend: policy.resend }),
    useMobileBotBackups: () => ({ loaded: true, backups: { supported: policy.supported === true, botSelection: null, approvedFallbacks: policy.backups }, save: vi.fn() }),
  };
});
vi.mock("../../i18n/I18nProvider", () => ({ useFormattingLocale: () => policy.locale }));
vi.mock("../../state/environments", () => ({
  useEnvironments: () => ({ isReady: true, networkStatus: "online", presentationById: new Map(), environments: [{ environmentId: "env-studio", label: "mac-studio" }] }),
}));
vi.mock("../../state/presentation", async () => {
  const { Atom } = await import("effect/reactivity");
  const providers = new Map([["env", [{ instanceId: "codex", displayName: "Codex", models: [{ slug: "gpt-5", name: "GPT-5" }, { slug: "gpt-5-mini", name: "GPT-5 mini" }] }]]]);
  return { environmentPresentations: { providersByEnvironmentAtom: Atom.make(providers) } };
});
vi.mock("../../lib/appState", () => ({ useAppActive: () => true, useReduceMotionEnabled: () => false }));
vi.mock("../../state/entities", () => ({ useThreadShell: () => null }));
vi.mock("../../state/use-thread-detail", () => ({ useThreadVisibleTurnItems: () => [] }));
vi.mock("./useMobileGoatBotHomeMode", () => ({ useMobileGoatBotHomeMode: () => ({ botRef: null }) }));

const SEL = { instanceId: "codex", model: "gpt-5" };
const refused = (unavailable: Record<string, unknown>) => [
  { type: "input.accepted", inputId: "in-1", text: "Summarize the PR" },
  { type: "run.started", runId: "r-1", inputIds: ["in-1"] },
  { type: "request.opened", requestId: "rq-1", runId: "r-1", kind: "resend" },
  { type: "run.finished", runId: "r-1", outcome: "failed", modelUnavailable: unavailable },
];
const scout = { botId: "scout", name: "Scout", role: "member", color: null, avatar: null, environmentId: "env-studio", sessionThreadId: "t-scout", state: "active" } as unknown as BotProfile;
const dock = (c: HTMLElement) => c.querySelector<HTMLElement>('[data-testid="goat-bot-model-dock"]');
const buttonNamed = (c: HTMLElement | null, label: string) => [...(c?.querySelectorAll("button") ?? [])].find((b) => b.textContent === label);

beforeEach(() => {
  setupTaskNavigation();
  setupComposer();
  navigation.navigate.mockReset();
  screenSession.retryAvailability.mockReset();
  screenSession.availability = "ready";
  screenSession.environmentId = "env";
  screenSession.threadId = "t-main";
  policy.supported = true;
  policy.lines = [];
  policy.backups = [];
  policy.locale = "en-US";
  policy.replyOverride.mockClear();
  policy.resend.mockClear();
});

it("Use for this reply sends the held text once on a same-provider model; the bot and its thread are not changed", async () => {
  policy.lines = refused({ reason: "options_unsupported", selection: { ...SEL, options: [{ id: "reasoningEffort", value: "xhigh" }] }, unsupportedOptions: ["reasoningEffort"] });
  const view = await render(<GoatBotScreen visible />);
  try {
    const d = dock(view.container);
    expect(d?.textContent).toContain("GPT-5 doesn't support reasoningEffort");
    expect(d?.getAttribute("data-live")).toBe("polite");
    expect(buttonNamed(d, "View available models")).toBeDefined();
    await act(async () => buttonNamed(d, "Use for this reply")?.click());
    expect(policy.replyOverride).toHaveBeenCalledWith({ threadId: "t-main", text: "Summarize the PR", selection: SEL, threadProvider: "codex", requestId: "rq-1", clientRequestId: "bot-model-override:r-1" });
    expect(navigation.dispatch).not.toHaveBeenCalled();
  } finally {
    await view.unmount();
  }
});

it("a refused override keeps the dock with its error and retries under the same clientRequestId", async () => {
  policy.lines = refused({ reason: "options_unsupported", selection: { ...SEL, options: [{ id: "reasoningEffort", value: "xhigh" }] }, unsupportedOptions: ["reasoningEffort"] });
  policy.replyOverride.mockImplementation(async () => ({ ok: false, message: "The connection dropped before the computer answered. Try again: it is sent at most once.", unavailable: null }) as never);
  const view = await render(<GoatBotScreen visible />);
  try {
    await act(async () => buttonNamed(dock(view.container), "Use for this reply")?.click());
    expect(dock(view.container)?.textContent).toContain("Try again: it is sent at most once.");
    await act(async () => buttonNamed(dock(view.container), "Use for this reply")?.click());
    const ids = policy.replyOverride.mock.calls.map((c) => (c[0] as { clientRequestId: string }).clientRequestId);
    expect(ids).toEqual(["bot-model-override:r-1", "bot-model-override:r-1"]);
  } finally {
    policy.replyOverride.mockImplementation(async () => ({ ok: true }));
    await view.unmount();
  }
});

it("after an uncertain attempt the model choice is locked to the first model, so a second copy cannot be queued", async () => {
  policy.lines = refused({ reason: "model_unavailable", selection: SEL });
  policy.backups = [{ selection: { instanceId: "codex", model: "gpt-5-nano" } }];
  policy.replyOverride.mockImplementation(async () => ({ ok: false, message: "The connection dropped before the computer answered. Try again: it is sent at most once.", unavailable: null }) as never);
  const view = await render(<GoatBotScreen visible />);
  try {
    const chip = (label: string) => [...(dock(view.container)?.querySelectorAll<HTMLButtonElement>("button") ?? [])].find((b) => b.textContent === label);
    expect(chip("gpt-5-nano")).toBeDefined();
    expect(chip("GPT-5 mini")?.disabled).toBe(false);
    await act(async () => buttonNamed(dock(view.container), "Use for this reply")?.click());
    // The other model is now off; the retry repeats gpt-5-nano under the same key.
    expect(chip("GPT-5 mini")?.disabled).toBe(true);
    await act(async () => chip("GPT-5 mini")?.click());
    await act(async () => buttonNamed(dock(view.container), "Use for this reply")?.click());
    const calls = policy.replyOverride.mock.calls.map((c) => c[0] as { clientRequestId: string; selection: unknown });
    expect(calls.map((c) => c.clientRequestId)).toEqual(["bot-model-override:r-1", "bot-model-override:r-1"]);
    expect(calls.map((c) => c.selection)).toEqual([{ instanceId: "codex", model: "gpt-5-nano" }, { instanceId: "codex", model: "gpt-5-nano" }]);
  } finally {
    policy.replyOverride.mockImplementation(async () => ({ ok: true }));
    await view.unmount();
  }
});

it("a held input outside the loaded history keeps the hold: no one-reply resend", async () => {
  const lines = refused({ reason: "options_unsupported", selection: { ...SEL, options: [{ id: "reasoningEffort", value: "xhigh" }] }, unsupportedOptions: ["reasoningEffort"] });
  lines[1] = { type: "run.started", runId: "r-1", inputIds: ["in-1", "in-older"] };
  policy.lines = lines;
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(buttonNamed(dock(view.container), "Use for this reply")).toBeUndefined();
    expect(buttonNamed(dock(view.container), "View available models")).toBeDefined();
  } finally {
    await view.unmount();
  }
});

it("without the host's bot model policy the dock offers the models list, never a one-reply model", async () => {
  policy.supported = false;
  policy.lines = refused({ reason: "model_unavailable", selection: SEL });
  const view = await render(<GoatBotScreen visible />);
  try {
    const d = dock(view.container);
    expect(d?.textContent).toContain("GPT-5 isn't available right now");
    expect(buttonNamed(d, "Use for this reply")).toBeUndefined();
    await act(async () => buttonNamed(d, "View available models")?.click());
    expect(navigation.dispatch).toHaveBeenCalledWith(expect.objectContaining({ name: "SettingsGoatBot" }));
    expect(policy.replyOverride).not.toHaveBeenCalled();
  } finally {
    await view.unmount();
  }
});

it.each([
  ["unauthenticated", "Codex is signed out", "Sign in"],
  ["not_installed", "Codex isn't installed on this machine", "Setup guide"],
  ["worker_only_model", "Model unavailable on chat machine", "Choose chat model"],
  ["cross_provider_unsupported", "This host can't answer one reply on another provider yet", "Bot settings"],
])("%s names its one cause and one action", async (reason, title, label) => {
  policy.lines = refused({ reason, selection: SEL });
  const view = await render(<GoatBotScreen visible />);
  try {
    const d = dock(view.container);
    expect(d?.textContent).toContain(title);
    expect(buttonNamed(d, label)).toBeDefined();
    if (reason === "unauthenticated") {
      await act(async () => buttonNamed(d, label)?.click());
      expect(navigation.navigate).toHaveBeenCalledWith("SettingsProviderAccounts", { environmentId: "env", instanceId: "codex" });
    }
  } finally {
    await view.unmount();
  }
});

it("while it checks the model, Send stays off and the draft stays in the box", async () => {
  policy.lines = refused({ reason: "unknown", selection: SEL });
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(dock(view.container)?.textContent).toContain("Checking connection and model");
    await typeInto(view.container, "Keep this");
    const send = view.container.querySelector<HTMLButtonElement>('button[aria-label="Send message"]');
    expect(send?.disabled).toBe(true);
    await act(async () => send?.click());
    expect(screenSession.send).not.toHaveBeenCalled();
    expect(view.container.querySelector<HTMLInputElement>('[aria-label="Message GOAT Bot"]')?.value).toBe("Keep this");
    await act(async () => buttonNamed(dock(view.container), "Check again")?.click());
    expect(policy.resend).toHaveBeenCalledWith("t-main", "rq-1");
  } finally {
    await view.unmount();
  }
});

it("Korean: the owner's copy", async () => {
  policy.locale = "ko-KR";
  policy.lines = refused({ reason: "unknown", selection: SEL });
  const view = await render(<GoatBotScreen visible />);
  try {
    expect(dock(view.container)?.textContent).toContain("연결과 모델 확인 중");
    expect(buttonNamed(dock(view.container), "다시 확인")).toBeDefined();
  } finally {
    await view.unmount();
  }
});

it("B3: a member bot's machine away keeps its pin and offers Reconnect machine in place of the banner", async () => {
  screenSession.availability = "offline";
  composer.canSend = false;
  screenSession.environmentId = "env-studio";
  screenSession.threadId = "t-scout";
  const view = await render(<GoatBotScreen visible member={scout} />);
  try {
    const d = dock(view.container);
    expect(d?.textContent).toContain("mac-studio offline");
    expect(d?.textContent).not.toMatch(/last checked/);
    expect(view.container.textContent).not.toContain("Messages will be available when it reconnects");
    expect(view.container.textContent).not.toMatch(/move|migrat/i);
    await act(async () => buttonNamed(d, "Reconnect machine")?.click());
    expect(screenSession.retryAvailability).toHaveBeenCalled();
  } finally {
    await view.unmount();
  }
});

it("a reply's caption shows only confirmed facts, never the requested model", async () => {
  policy.lines = [
    { type: "run.started", runId: "r-2", inputIds: [] },
    { type: "run.accepted", runId: "r-2", actualExecution: { requested: { instanceId: "codex", model: "gpt-5-pro" }, provider: { status: "confirmed", value: "codex" }, model: { status: "unknown" }, options: { status: "unknown" }, machine: { status: "confirmed", value: "n1" }, fallbackReason: { kind: "approved_fallback", defaultSelection: SEL } } },
    { type: "item.completed", runId: "r-2", item: { type: "assistant_message", id: "m-1" } },
  ];
  screenSession.rows = [{ kind: "bot", id: "m-1", text: "Done.", createdAt: "2026-10-12T09:40:00Z", tone: "reply", proactive: false, replyTo: null, options: [], firstInGroup: true, groupPosition: "single" } as GoatBotRow];
  const view = await render(<GoatBotScreen visible />);
  try {
    const caption = view.container.querySelector('[aria-label^="Ran on: "]');
    expect(caption?.getAttribute("aria-label")).toBe("Ran on: Codex · n1 · Backup model");
    const chips = [...(caption?.querySelectorAll('[data-testid^="execution-chip-"]') ?? [])];
    expect(chips.map((node) => node.textContent)).toEqual(["Codex", "n1", "Backup model"]);
    expect(caption?.textContent).not.toContain("·");
    expect(view.container.textContent).not.toContain("gpt-5-pro");
    expect(dock(view.container)).toBeNull();
  } finally {
    await view.unmount();
  }
});
