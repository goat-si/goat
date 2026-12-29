import { act, createElement, Fragment, useLayoutEffect, type ComponentType, type ReactNode } from "react";

interface ListProps {
  readonly data: readonly unknown[];
  readonly renderItem: (info: { item: unknown; index: number }) => ReactNode;
  readonly keyExtractor?: (item: unknown, index: number) => string;
  readonly ListFooterComponent?: ComponentType | ReactNode;
  readonly className?: string;
  readonly ref?: { current: unknown } | ((value: unknown) => void);
}

// Loaded from hoisted vi.mock factories. Keep this module independent of BotChat and the host.
export function legendListMock(scroll?: { scrollToEnd(): void; scrollToIndex(): void; scrollToOffset(): void }) {
  function LegendList(props: ListProps) {
    useLayoutEffect(() => {
      const handle = {
        scrollToEnd: scroll?.scrollToEnd ?? (() => {}),
        scrollToIndex: scroll?.scrollToIndex ?? (() => {}),
        scrollToOffset: scroll?.scrollToOffset ?? (() => {}),
        getScrollableNode: () => null,
        getState: () => ({ listen: () => () => {}, scroll: 0, scrollLength: 0, contentLength: 0, isAtEnd: true }),
      };
      if (typeof props.ref === "function") props.ref(handle);
      else if (props.ref) props.ref.current = handle;
    }, [props.ref]);
    const footer = props.ListFooterComponent;
    return (
      <div className={props.className} data-mock-legend-list="">
        {props.data.map((item, index) => (
          <Fragment key={props.keyExtractor ? props.keyExtractor(item, index) : String(index)}>
            {props.renderItem({ item, index })}
          </Fragment>
        ))}
        {typeof footer === "function" ? createElement(footer) : (footer ?? null)}
      </div>
    );
  }
  return { LegendList };
}

export function textbox(host: HTMLElement): HTMLElement {
  const el = host.querySelector<HTMLElement>('[data-goat2-composer] [role="textbox"]');
  if (!el) throw new Error("no composer textbox");
  return el;
}

export function pasteText(box: HTMLElement, text: string) {
  const paste = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
  Object.defineProperty(paste, "clipboardData", {
    value: { getData: (type: string) => (type === "text/plain" ? text : ""), files: [], items: [], types: ["text/plain"] },
  });
  act(() => {
    box.dispatchEvent(new KeyboardEvent("keydown", { key: "v", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    box.dispatchEvent(paste);
  });
}

export async function pressEnter(box: HTMLElement, key: KeyboardEventInit = {}) {
  await act(async () => {
    box.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...key }));
    await Promise.resolve();
  });
}

export function typeAndSend(host: HTMLElement, text: string, key: KeyboardEventInit = {}) {
  const box = textbox(host);
  pasteText(box, text);
  return pressEnter(box, key);
}

// Only drain microtasks. Remote model tests control the retry timer separately.
export async function flushCommands() {
  await act(async () => {
    for (let i = 0; i < 10; i += 1) await Promise.resolve();
  });
}

export function setInputValue(input: HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

export const tabs = (root: HTMLElement) => [...root.querySelectorAll<HTMLElement>("[data-bot-chat-tab]")];
export const activeTab = (root: HTMLElement) =>
  root.querySelector<HTMLElement>("[data-bot-chat-tab][aria-selected=true]")?.dataset.botChatTab ?? null;
