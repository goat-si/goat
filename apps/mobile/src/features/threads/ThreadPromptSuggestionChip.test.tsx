// @vitest-environment jsdom
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import {
  clearGoat2PromptSuggestionsForTests,
  dismissGoat2PromptSuggestion,
  setGoat2PromptSuggestion,
} from "@goat2/client-runtime/goat2/prompt-suggestions";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import { ThreadPromptSuggestionChip } from "./ThreadPromptSuggestionChip";

vi.mock("react-native", () => ({
  View: ({ children, testID }: { children?: ReactNode; testID?: string }) => (
    <div data-testid={testID}>{children}</div>
  ),
  Pressable: ({
    children,
    onPress,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    accessibilityLabel?: string;
  }) => (
    <button aria-label={accessibilityLabel} onClick={onPress}>
      {children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => <i /> }));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT:
    () =>
    (text: string, vars?: Record<string, string>): string =>
      text.replace(/\{(\w+)\}/g, (_, name: string) => vars?.[name] ?? ""),
}));

const ENV = "env_1" as EnvironmentId;
const THREAD = "thr_1" as ThreadId;
const suggestion = (sourceRunId: string, text: string) => ({
  text,
  sourceRunId,
  generatedAt: "2026-12-12T08:00:00.000Z",
});

interface Gate {
  idle?: boolean;
  needsYou?: boolean;
  planMode?: boolean;
  draftEmpty?: boolean;
}

let root: Root | null = null;
let host: HTMLDivElement | null = null;

async function render(gate: Gate, onFill: (text: string) => void = () => {}) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  host ??= document.createElement("div");
  root ??= createRoot(host);
  await act(async () =>
    root?.render(
      <ThreadPromptSuggestionChip
        environmentId={ENV}
        threadId={THREAD}
        idle={gate.idle ?? true}
        needsYou={gate.needsYou ?? false}
        planMode={gate.planMode ?? false}
        draftEmpty={gate.draftEmpty ?? true}
        onFill={onFill}
      />,
    ),
  );
  return host;
}

afterEach(async () => {
  await act(async () => root?.unmount());
  root = null;
  host = null;
  clearGoat2PromptSuggestionsForTests();
});

describe("ThreadPromptSuggestionChip", () => {
  it("shows only for an idle thread with nobody waiting, plan mode off and an empty composer", async () => {
    setGoat2PromptSuggestion(ENV, THREAD, suggestion("run_1", "Run the tests"));
    expect((await render({})).textContent).toContain("Run the tests");
    expect((await render({ idle: false })).textContent).toBe("");
    expect((await render({ needsYou: true })).textContent).toBe("");
    expect((await render({ planMode: true })).textContent).toBe("");
    expect((await render({ draftEmpty: false })).textContent).toBe("");
  });

  it("tapping fills the composer without sending and hides it for that run", async () => {
    setGoat2PromptSuggestion(ENV, THREAD, suggestion("run_1", "Run the tests"));
    const onFill = vi.fn();
    const el = await render({}, onFill);
    const use = el.querySelector('button[aria-label="Use suggestion: Run the tests"]') as HTMLButtonElement;
    await act(async () => use.click());
    expect(onFill).toHaveBeenCalledExactlyOnceWith("Run the tests");
    // The draft is cleared again (say the person deletes it): the taken suggestion stays gone.
    expect((await render({ draftEmpty: true })).textContent).toBe("");
  });

  it("x and typing dismiss it for its run; the next run's suggestion shows again", async () => {
    setGoat2PromptSuggestion(ENV, THREAD, suggestion("run_1", "Run the tests"));
    const el = await render({});
    const dismiss = el.querySelector('button[aria-label="Dismiss suggestion"]') as HTMLButtonElement;
    await act(async () => dismiss.click());
    expect(el.textContent).toBe("");

    await act(async () => setGoat2PromptSuggestion(ENV, THREAD, suggestion("run_2", "Open a PR")));
    expect(el.textContent).toContain("Open a PR");

    // What the composer does on a keystroke.
    await act(async () => dismissGoat2PromptSuggestion(String(ENV), String(THREAD)));
    expect((await render({ draftEmpty: true })).textContent).toBe("");
    // A resubscribe replaying the same run's suggestion does not bring it back.
    await act(async () => setGoat2PromptSuggestion(ENV, THREAD, suggestion("run_2", "Open a PR")));
    expect(el.textContent).toBe("");
  });
});
