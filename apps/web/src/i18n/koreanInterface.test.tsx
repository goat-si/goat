// @vitest-environment jsdom
// The gate for interface words that stay English in another language: the thread menus, the command palette, the approval
// card and a failed thread are opened in Korean, with sample data that has no English word in it. Every English word left
// is an interface word somebody wrote into the code. scripts/lib/web-i18n-hardcoded.ts reads the source for the same
// fault; this test also sees words that reach the screen through data, such as the work log's fixed titles.
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import type { RuntimeRequestId } from "@goat2/contracts";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";

vi.mock("@legendapp/list/react", () => ({
  LegendList: (props: {
    readonly data: ReadonlyArray<unknown>;
    readonly renderItem: (info: { readonly item: unknown; readonly index: number }) => unknown;
    readonly keyExtractor?: (item: unknown, index: number) => string;
    readonly ListFooterComponent?: unknown;
  }) => {
    const { createElement: h, Fragment } = require("react");
    return h("div", null, props.data.map((entry, index) =>
      h(Fragment, { key: props.keyExtractor ? props.keyExtractor(entry, index) : String(index) }, props.renderItem({ item: entry, index }))),
      typeof props.ListFooterComponent === "function" ? h(props.ListFooterComponent) : props.ListFooterComponent ?? null);
  },
}));

import { openCommandPalette } from "../commandPaletteBus";

// GOAT 1's texts reach the screen through gt(). Under Node i18n.tsx loads no catalog for it, so the test gives it the
// lifted Korean one. A text written into the code without gt() stays English, and so does one the catalog lacks.
vi.mock("gt-react", async (original) => {
  const real = await original<typeof import("gt-react")>();
  const { default: english } = await import("./lifted-translations/en.json");
  const { default: korean } = await import("./lifted-translations/ko.json");
  const byText = new Map(Object.entries(english).map(([id, text]) => [text as unknown, (korean as Record<string, unknown>)[id]]));
  const translate = (text: string, vars?: Record<string, unknown>): string => {
    const found = byText.get(text);
    return (typeof found === "string" ? found : text).replace(/\{(\w+)\}/g, (match, name: string) => String(vars?.[name] ?? match));
  };
  return {
    ...real,
    useGT: () => translate,
    useMessages: () => {
      const message = real.useMessages();
      return (text: string) => translate(message(text) ?? "");
    },
  };
});
import { OpenCommandPaletteDialog } from "../components/CommandPalette";
import { ComposerPendingApprovalActions } from "../components/chat/ComposerPendingApprovalActions";
import { ComposerPendingApprovalPanel } from "../components/chat/ComposerPendingApprovalPanel";
import { buildDraftActionMenuItems, buildThreadActionMenuItems, type ThreadActionMenuState } from "../components/threadActionMenu.logic";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item as makeItem, line as makeLine } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { LogLine } from "../host/wire.ts";
import { V1I18n } from "../i18n.tsx";
import { setGoat2HostProjects } from "../newThreadDraft";
import { clearPalettePortStateForTests } from "../palette/palettePort";
import { V1CommandPalette } from "../palette/V1CommandPalette";
import type { PendingApproval } from "../session-logic";
import { V1ThreadTimeline } from "../timeline/V1ThreadTimeline.tsx";
import { setWebLocaleForTest } from "./index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

/** Product, protocol and key names, and "diff", which Korean borrows: the same word in every language. */
const NAMES = /\b(?:[Dd]iff|GOAT|GitHub|GitLab|Bitbucket|Azure DevOps|Git|SSH|URL|HTTPS?|MCP|ID|PR|TUI|CLI|API|JSON|Markdown|Linear|Slack|Snap ?Shot|Codex|Claude|Finder|Labs|Working|Enter|Esc|Backspace|Tab|Shift|Ctrl|Alt|Cmd)\b/g;
const LABEL_ATTRIBUTES = ["aria-label", "title", "placeholder", "alt", "aria-description"] as const;

const english = (text: string): boolean => /[A-Za-z]{2,}/.test(text.replace(NAMES, ""));

function wordsOf(root: ParentNode): string[] {
  const words: string[] = [];
  for (const element of root.querySelectorAll("*")) {
    if (element.closest("style, script, kbd, code, pre")) continue;
    for (const name of LABEL_ATTRIBUTES) {
      const value = element.getAttribute(name);
      if (value) words.push(value);
    }
    for (const node of element.childNodes) {
      if (node.nodeType === Node.TEXT_NODE && node.textContent?.trim()) words.push(node.textContent.trim());
    }
  }
  return words;
}

function expectKorean(words: readonly string[], minimum: number): void {
  expect([...new Set(words.filter(english))]).toEqual([]);
  // Proof that the surface really was open: a blank render has no English in it either.
  expect(words.filter((word) => /[가-힣]/.test(word)).length).toBeGreaterThanOrEqual(minimum);
}

let container: HTMLDivElement;
let root: Root;

beforeAll(() => OpenCommandPaletteDialog.preload(), 30_000);

beforeEach(() => {
  localStorage.clear();
  setWebLocaleForTest("ko");
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
  window.matchMedia = ((media: string) => ({
    matches: false, media, onchange: null, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {},
    dispatchEvent: () => false,
  })) as unknown as typeof window.matchMedia;
  Element.prototype.scrollIntoView ??= () => {};
  Element.prototype.getAnimations ??= () => [];
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  clearPalettePortStateForTests();
  setGoat2HostProjects([], null);
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

const show = (node: ReactNode) => act(async () => root.render(createElement(V1I18n, { children: node })));

interface MenuEntry { readonly label: string; readonly detail?: string | undefined; readonly children?: readonly MenuEntry[] | undefined }
const menuWords = (items: readonly MenuEntry[]): string[] =>
  items.flatMap((entry) => [entry.label, ...(entry.detail ? [entry.detail] : []), ...menuWords(entry.children ?? [])]);

it("opens the thread menus without an English word", () => {
  const state = (on: boolean): ThreadActionMenuState => ({
    canOperate: true, canOpenSshHandoff: true, canFollowWithBot: true, canFind: true, canRename: true, branch: "가지",
    projectFilter: { label: "예시", isActive: on }, isPinned: on, isSettled: on, autoSettleEnabled: on, isSnoozed: on,
    canSnoozeNow: true, isRegeneratingTitle: on, canPromote: true, isRunning: false, hasCompletedRun: true,
    supports: { settlement: true, autoSettleOptOut: true, snooze: true, pinning: true, titleRegeneration: true },
    snoozePresets: [], canShareWithGuest: true, canTurnIntoProject: true,
    fork: { canFork: true, canForkIntoWorktree: !on, inWorktree: on, needsServerUpdate: on },
  });
  expectKorean([
    ...menuWords(buildThreadActionMenuItems(state(false))),
    ...menuWords(buildThreadActionMenuItems(state(true))),
    ...menuWords(buildDraftActionMenuItems({ hasPath: true, hasBranch: true, hasProject: true })),
  ], 45);
});

const PROJECT = {
  id: "p1", title: "예시", workspaceRoot: "/", defaultModelSelection: null, scripts: [],
  createdAt: "2026-11-28T00:00:00.000Z", updatedAt: "2026-11-28T00:00:00.000Z", deletedAt: null,
} as Project;

const threadCard = (id: string): ThreadCard => ({
  ...Object.values(demoWorld().threads)[0]!.card, id, kind: "user", title: "로그인 정리", projectId: "p1", sideChatOf: undefined,
}) as unknown as ThreadCard;

it("opens the command palette, its actions and Add project without an English word", async () => {
  setGoat2HostProjects([PROJECT], null);
  const cards = { t1: threadCard("t1") };
  await show(createElement(V1CommandPalette, {
    browse: async () => ({ parentPath: "/", entries: [] }),
    openProjectFolder: async () => ({ project: PROJECT, created: true }),
    cards: () => cards,
    openThread: vi.fn(), openNewThread: vi.fn(), openBot: vi.fn(), projectsUnavailable: () => null, searcher: null, connected: true,
    bots: [], cwd: "/", activeThreadId: "t1",
  }));
  const words: string[] = [];
  const read = () => {
    const palette = document.querySelector('[data-testid="command-palette"]');
    expect(palette).not.toBeNull();
    words.push(...wordsOf(palette!));
  };
  await act(async () => { openCommandPalette(); });
  read();
  const input = document.querySelector<HTMLInputElement>('[data-testid="command-palette"] input')!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, ">");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  read();
  await act(async () => { openCommandPalette({ open: "add-project" }); });
  read();
  expectKorean(words, 30);
});

it.each(["command", "file-read", "file-change", "permission", "mcp-elicitation"] as const)(
  "shows the %s approval card without an English word", async (requestKind) => {
    const approval = {
      requestId: "r1" as RuntimeRequestId, requestKind, createdAt: "2026-12-01T10:00:00.000Z", responseCapability: "live",
    } as PendingApproval;
    await show([
      createElement(ComposerPendingApprovalPanel, { key: "panel", approval, pendingCount: 2 }),
      createElement(ComposerPendingApprovalPanel, { key: "gone", approval: { ...approval, responseCapability: "not_resumable" }, pendingCount: 1 }),
      createElement(ComposerPendingApprovalActions, {
        key: "actions", requestId: approval.requestId, isResponding: false, canRespond: true, onRespondToApproval: async () => undefined,
      }),
    ]);
    expectKorean(wordsOf(container), 5);
  });

it("shows a failed thread, its questions and its approvals without an English word, whether or not a reason came with the failure", async () => {
  const at = "2026-12-01T10:00:00.000Z";
  const end = "2026-12-01T10:12:00.000Z";
  const world = demoWorld();
  const card = { ...threadCard("t1"), lastRun: { runId: "run", outcome: "failed", finishedAt: end } } as unknown as ThreadCard;
  const done = (seq: number, id: string, body: Parameters<typeof makeItem>[4]) =>
    makeLine(seq, at, { type: "item.completed", runId: "run", engineLocator: null, item: makeItem("t1", "run", id, at, body) });
  const lines = [
    makeLine(1, at, { type: "run.started", runId: "run", inputIds: ["in"], generation: 1, engineRef: null }),
    makeLine(2, at, { type: "input.accepted", inputId: "in", text: "로그인을 정리해 줘", mode: "followup", from: { kind: "user" } } as unknown as Parameters<typeof makeLine>[2]),
    done(3, "approval", { type: "approval_request", requestId: "q1", requestKind: "command", prompt: "실행할까요?" } as unknown as Parameters<typeof makeItem>[4]),
    done(4, "question", { type: "user_input_request", requestId: "q2", questions: [] } as unknown as Parameters<typeof makeItem>[4]),
    done(5, "error", { type: "error", status: "failed", failure: { class: "provider_error", message: "요청이 너무 많습니다", code: null, retryable: true } } as unknown as Parameters<typeof makeItem>[4]),
    done(6, "retried", { type: "error", status: "failed", retry: { attempt: 3, maxAttempts: 5, retryDelayMs: null }, failure: { class: "transport_error", message: "연결이 끊겼습니다", code: null, retryable: true } } as unknown as Parameters<typeof makeItem>[4]),
    done(7, "limit", { type: "error", status: "failed", failure: { class: "usage_limit", message: "내일 다시 시도하세요", code: null, retryable: false } } as unknown as Parameters<typeof makeItem>[4]),
    done(8, "command", { type: "command_execution", input: "w", output: "", exitCode: 1 } as unknown as Parameters<typeof makeItem>[4]),
    done(9, "handoff", { type: "handoff", contextHandoffId: "h", fromProviderInstanceIds: ["codex"], toProviderInstanceId: "claudeAgent", toModel: "claude-opus-5-5", strategy: "full_thread_summary", summary: "", handoffStatus: "ready", coveredRunOrdinals: { from: 1, to: 3 } } as unknown as Parameters<typeof makeItem>[4]),
    makeLine(10, end, { type: "run.finished", runId: "run", outcome: "failed", reason: "요청이 너무 많습니다" }),
    makeLine(11, end, { type: "run.started", runId: "silent", inputIds: [], generation: 1, engineRef: null }),
    makeLine(12, end, { type: "run.finished", runId: "silent", outcome: "failed" }),
  ] as LogLine[];
  world.threads.t1 = { card, lines: [...lines] };
  const client = new HostClient(new FakeHost(world, { connect: "open" }), { outbox: memoryStorage(), cache: null, demo: null });
  await show(createElement(HostProvider, {
    value: { client, now: () => new Date(end), desktop: false, build: null },
    children: createElement(V1ThreadTimeline, { threadId: "t1", cwd: "/", lines, streaming: {}, onOpenThread: vi.fn() }),
  } as Parameters<typeof HostProvider>[0]));
  // Open every folded group, so the rows inside count too.
  for (let pass = 0; pass < 3; pass++) {
    const closed = [...container.querySelectorAll<HTMLElement>('[aria-expanded="false"]')];
    if (closed.length === 0) break;
    await act(async () => { for (const button of closed) button.click(); });
  }
  expect(container.textContent).toContain("요청이 너무 많습니다");
  expect(container.textContent).toContain("턴 3개를 넘겼어요");
  expectKorean(wordsOf(container), 10);
});
