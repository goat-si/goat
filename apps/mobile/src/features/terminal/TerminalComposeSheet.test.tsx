// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("react-native-safe-area-context", () => ({
  useSafeAreaInsets: () => ({ top: 0, bottom: 0, left: 0, right: 0 }),
}));
vi.mock("../../components/ui/ModalSheet", () => ({
  ModalSheet: (props: { readonly title: string; readonly children: ReactNode }) => (
    <div data-sheet={props.title}>{props.children}</div>
  ),
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { readonly children?: ReactNode }) => <span>{props.children}</span>,
}));
vi.mock("../../components/ui/Button", () => ({
  Button: (props: {
    readonly label: string;
    readonly disabled?: boolean;
    readonly onPress?: () => void;
  }) => (
    <button
      type="button"
      data-button={props.label}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.label}
    </button>
  ),
}));
vi.mock("react-native", () => ({
  View: (props: { readonly children?: ReactNode }) => <div>{props.children}</div>,
  TextInput: (props: {
    readonly testID?: string;
    readonly value?: string;
    readonly onChangeText?: (text: string) => void;
  }) => (
    <textarea
      data-testid={props.testID}
      value={props.value}
      onChange={(event) => props.onChangeText?.(event.target.value)}
    />
  ),
}));

import { TerminalComposeSheet } from "./TerminalComposeSheet";

const roots: Array<ReturnType<typeof createRoot>> = [];
afterEach(async () => {
  for (const root of roots.splice(0)) await act(() => root.unmount());
});

const PALETTE = {
  foreground: "#0d0d0d",
  mutedForeground: "#5d5d5d",
  border: "#ececec",
  surface: "#ffffff",
} as const;

async function renderSheet(onSend: (payload: string) => Promise<boolean> | void, onClose: () => void) {
  const container = document.createElement("div");
  const root = createRoot(container);
  roots.push(root);
  await act(() =>
    root.render(<TerminalComposeSheet palette={PALETTE} onSend={onSend} onClose={onClose} />),
  );
  return container;
}

it("sends Korean multi-line text as a bracketed paste with CR on Send & Enter", async () => {
  const onSend = vi.fn(async () => true);
  const onClose = vi.fn();
  const container = await renderSheet(onSend, onClose);

  const sendBtn = container.querySelector('[data-button="Send & Enter"]') as HTMLButtonElement;
  const pasteBtn = container.querySelector('[data-button="Paste"]') as HTMLButtonElement;
  expect(sendBtn.disabled).toBe(true);
  expect(pasteBtn.disabled).toBe(true);

  const input = container.querySelector('[data-testid="terminal-compose-input"]') as HTMLTextAreaElement;
  await act(() => {
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
    setter.call(input, "한글 명령어\n두번째 줄");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });

  expect(sendBtn.disabled).toBe(false);
  await act(async () => {
    sendBtn.click();
  });

  expect(onSend).toHaveBeenCalledWith("\u001b[200~한글 명령어\r두번째 줄\u001b[201~\r");
  expect(onClose).toHaveBeenCalledOnce();
});

it("sends bracketed paste without CR on Paste", async () => {
  const onSend = vi.fn(async () => true);
  const onClose = vi.fn();
  const container = await renderSheet(onSend, onClose);

  const input = container.querySelector('[data-testid="terminal-compose-input"]') as HTMLTextAreaElement;
  await act(() => {
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
    setter.call(input, "git status");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });

  const pasteBtn = container.querySelector('[data-button="Paste"]') as HTMLButtonElement;
  await act(async () => {
    pasteBtn.click();
  });

  expect(onSend).toHaveBeenCalledWith("\u001b[200~git status\u001b[201~");
  expect(onClose).toHaveBeenCalledOnce();
});

it("keeps the sheet open and preserves text when onSend returns false", async () => {
  const onSend = vi.fn(async () => false);
  const onClose = vi.fn();
  const container = await renderSheet(onSend, onClose);

  const input = container.querySelector('[data-testid="terminal-compose-input"]') as HTMLTextAreaElement;
  await act(() => {
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!;
    setter.call(input, "important command");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });

  const sendBtn = container.querySelector('[data-button="Send & Enter"]') as HTMLButtonElement;
  await act(async () => {
    sendBtn.click();
  });

  expect(onSend).toHaveBeenCalledOnce();
  expect(onClose).not.toHaveBeenCalled();
  expect(input.value).toBe("important command");
});
