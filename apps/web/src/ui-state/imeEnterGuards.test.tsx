// @vitest-environment jsdom
// P13 Wave A (ime-enter-guard-missing 31 -> 0): Enter handlers ignore the Enter that belongs to an IME composition
// (Korean, Japanese, Chinese). Two shapes reach a keydown handler: isComposing while the syllable is still open, and
// keyCode 229 on the macOS WebKit/Electron keydown that confirms it (isComposing already false). A plain Enter still acts.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BotChatTabBar, type BotChatTabBarProps } from "../bot-home/BotChatTabBar.tsx";
import { WorkLogButton } from "../components/chat/WorkLog.tsx";
import { FileGoToLine } from "../components/files/FileGoToLine.tsx";
import { AddMachineSshTab, type AddMachineSshTabProps } from "../fleet/addMachine/AddMachineSshTab.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

function render(node: ReactNode): HTMLElement {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

type ImeState = "plain" | "composing" | "keyCode229";

function keyDown(key: string, ime: ImeState): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, isComposing: ime === "composing" });
  Object.defineProperty(event, "keyCode", { value: ime === "keyCode229" ? 229 : key === "Enter" ? 13 : 0 });
  return event;
}

/** Both IME Enter shapes; the handler under test must ignore each of them. */
function pressImeEnters(target: Element) {
  act(() => {
    target.dispatchEvent(keyDown("Enter", "composing"));
    target.dispatchEvent(keyDown("Enter", "keyCode229"));
  });
}

function pressEnter(target: Element) {
  act(() => {
    target.dispatchEvent(keyDown("Enter", "plain"));
  });
}

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  act(() => {
    setter?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

function botChatTabBar(overrides: Partial<BotChatTabBarProps> = {}) {
  const props: BotChatTabBarProps = {
    tabs: [
      { threadId: "t-main", title: "Main", primary: true, running: false, unread: false },
      { threadId: "t-draft", title: "Draft", primary: false, running: false, unread: false },
    ],
    activeThreadId: "t-main",
    canReopen: false,
    busy: false,
    labels: { newChat: "New chat", close: "Close", reopen: "Reopen", rename: "Rename chat", tabs: "Chats" },
    onSelect: vi.fn(),
    onNew: vi.fn(),
    onClose: vi.fn(),
    onReopen: vi.fn(),
    onRename: vi.fn(),
    ...overrides,
  };
  return { props, host: render(<BotChatTabBar {...props} />) };
}

describe("IME Enter guards on text inputs that submit", () => {
  it("BotChatTabBar rename keeps the field open on an IME Enter and renames on a plain Enter", () => {
    const { props, host } = botChatTabBar();
    const tab = host.querySelector<HTMLElement>('[data-bot-chat-tab="t-draft"]')!;
    act(() => {
      tab.dispatchEvent(keyDown("F2", "plain"));
    });
    const input = host.querySelector<HTMLInputElement>('input[aria-label="Rename chat"]')!;
    expect(input).not.toBeNull();
    setInputValue(input, "회의록");

    pressImeEnters(input);
    expect(props.onRename).not.toHaveBeenCalled();
    expect(host.querySelector('input[aria-label="Rename chat"]')).not.toBeNull();

    pressEnter(input);
    expect(props.onRename).toHaveBeenCalledExactlyOnceWith("t-draft", "회의록");
    expect(host.querySelector('input[aria-label="Rename chat"]')).toBeNull();
  });

  it("FileGoToLine jumps only on a plain Enter", () => {
    const onSubmit = vi.fn();
    const host = render(<FileGoToLine contents={"a\nb\nc"} shortcut={null} onSubmit={onSubmit} onClose={vi.fn()} />);
    const input = host.querySelector<HTMLInputElement>('input[aria-label="Go to line"]')!;
    setInputValue(input, "2");

    pressImeEnters(input);
    expect(onSubmit).not.toHaveBeenCalled();

    pressEnter(input);
    expect(onSubmit).toHaveBeenCalledExactlyOnceWith(2);
  });

  it("AddMachineSshTab connects only on a plain Enter in the host field", () => {
    const onSubmit = vi.fn();
    const props: AddMachineSshTabProps = {
      hosts: [],
      target: "맥미니",
      user: "",
      portText: "",
      phase: { kind: "form" },
      busy: false,
      canForget: false,
      hasPenTab: false,
      onTargetChange: vi.fn(),
      onUserChange: vi.fn(),
      onPortChange: vi.fn(),
      onSubmit,
      onApprove: vi.fn(),
      onBackToForm: vi.fn(),
      onForget: vi.fn(async () => ({ ok: true })),
      onSwitchToPen: vi.fn(),
    };
    const host = render(<AddMachineSshTab {...props} />);
    const input = host.querySelector<HTMLInputElement>('input[name="ssh-host"]')!;
    expect(input).not.toBeNull();

    pressImeEnters(input);
    expect(onSubmit).not.toHaveBeenCalled();

    pressEnter(input);
    expect(onSubmit).toHaveBeenCalledTimes(1);
  });
});

describe("IME Enter guards on focusable rows and tabs", () => {
  it("BotChatTabBar selects a tab only on a plain Enter", () => {
    const { props, host } = botChatTabBar();
    const tab = host.querySelector<HTMLElement>('[data-bot-chat-tab="t-draft"]')!;

    pressImeEnters(tab);
    expect(props.onSelect).not.toHaveBeenCalled();

    pressEnter(tab);
    expect(props.onSelect).toHaveBeenCalledExactlyOnceWith("t-draft");
  });

  it("WorkLogButton expands only on a plain Enter", () => {
    const onClick = vi.fn();
    const host = render(<WorkLogButton label="Ran tests" onClick={onClick} />);
    const row = host.querySelector<HTMLElement>('[role="button"]')!;

    pressImeEnters(row);
    expect(onClick).not.toHaveBeenCalled();

    pressEnter(row);
    expect(onClick).toHaveBeenCalledTimes(1);
  });
});
