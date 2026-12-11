// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { V1I18n } from "../i18n";
import { HostedConnectionPill, HostedHostSwitcher } from "./HostedConnectionPill";
import type { HostedHostEntry } from "./hostedRuntime";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let container: HTMLDivElement | null = null;

afterEach(() => {
  act(() => root?.unmount());
  container?.remove();
  root = null;
  container = null;
  document.body.innerHTML = "";
});

function mountNode(node: React.ReactNode) {
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => {
    root!.render(<V1I18n>{node}</V1I18n>);
  });
  return container;
}

function makeEscape(opts: { isComposing?: boolean; keyCode?: number } = {}) {
  const event = new KeyboardEvent("keydown", {
    key: "Escape",
    bubbles: true,
    cancelable: true,
    isComposing: opts.isComposing ?? false,
  });
  if (opts.keyCode !== undefined) {
    Object.defineProperty(event, "keyCode", { value: opts.keyCode, configurable: true });
  }
  return event;
}

describe("HostedConnectionPill & HostedHostSwitcher dismissal, focus restoration, and IME Escape (PR-034)", () => {
  it("dismisses HostedConnectionPill on outside pointerdown, ignores IME Escape, and restores trigger focus on real Escape", () => {
    const outside = document.createElement("button");
    outside.textContent = "Outside";
    document.body.appendChild(outside);

    const host = mountNode(
      <HostedConnectionPill path="relay_e2ee" relayHost="relay.goat.dev" activeNodeId="node-1" />,
    );
    const trigger = host.querySelector<HTMLButtonElement>("[data-hosted-path-trigger]")!;
    expect(trigger).not.toBeNull();

    // Open popover.
    act(() => trigger.click());
    expect(host.querySelector("[data-hosted-path-popover]")).not.toBeNull();

    // Outside pointerdown closes popover.
    act(() => {
      outside.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, cancelable: true }));
    });
    expect(host.querySelector("[data-hosted-path-popover]")).toBeNull();

    // Re-open, focus inside popover, verify IME Escape (isComposing / keyCode 229) keeps it open.
    act(() => trigger.click());
    const popover = host.querySelector<HTMLElement>("[data-hosted-path-popover]")!;
    const innerFocusable = popover.querySelector<HTMLElement>("a, button")!;
    innerFocusable.focus();

    act(() => {
      innerFocusable.dispatchEvent(makeEscape({ isComposing: true }));
      innerFocusable.dispatchEvent(makeEscape({ isComposing: false, keyCode: 229 }));
    });
    expect(host.querySelector("[data-hosted-path-popover]")).not.toBeNull();

    // Real Escape closes popover, consumes the event, and restores focus to trigger.
    const realEsc = makeEscape();
    act(() => {
      innerFocusable.dispatchEvent(realEsc);
    });
    expect(realEsc.defaultPrevented).toBe(true);
    expect(host.querySelector("[data-hosted-path-popover]")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it("dismisses HostedHostSwitcher on outside pointerdown, ignores IME Escape, and restores trigger focus on real Escape", () => {
    const onSelectNode = vi.fn();
    const hosts: HostedHostEntry[] = [
      { nodeId: "node-a", name: "Mac Studio", role: "home", os: "macOS", online: true, lastSeenLabel: "now", runningThreads: 1, pendingApprovals: 0 },
      { nodeId: "node-b", name: "Mac mini", role: "child", os: "macOS", online: true, lastSeenLabel: "now", runningThreads: 0, pendingApprovals: 0 },
    ];
    const outside = document.createElement("div");
    document.body.appendChild(outside);

    const host = mountNode(
      <HostedHostSwitcher hosts={hosts} activeNodeId="node-a" onSelectNode={onSelectNode} />,
    );
    const trigger = host.querySelector<HTMLButtonElement>("[data-hosted-switcher-trigger]")!;

    act(() => trigger.click());
    expect(host.querySelector("[data-hosted-switcher-menu]")).not.toBeNull();

    act(() => {
      outside.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, cancelable: true }));
    });
    expect(host.querySelector("[data-hosted-switcher-menu]")).toBeNull();

    act(() => trigger.click());
    const menuItem = host.querySelector<HTMLButtonElement>('[data-hosted-switcher-menu] [role="menuitem"]')!;
    menuItem.focus();

    act(() => {
      menuItem.dispatchEvent(makeEscape({ isComposing: true }));
      menuItem.dispatchEvent(makeEscape({ isComposing: false, keyCode: 229 }));
    });
    expect(host.querySelector("[data-hosted-switcher-menu]")).not.toBeNull();

    const realEsc = makeEscape();
    act(() => {
      menuItem.dispatchEvent(realEsc);
    });
    expect(realEsc.defaultPrevented).toBe(true);
    expect(host.querySelector("[data-hosted-switcher-menu]")).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });
});
