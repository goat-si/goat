// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

const hostState = vi.hoisted(() => ({
  content: null as ReactNode,
  hostRef: { current: {} },
  popoverHeight: { set: vi.fn() },
  measuredY: 2,
}));

vi.mock("react-native", () => ({
  View: (props: {
    readonly children?: ReactNode;
    readonly style?: unknown;
    readonly ref?: { current: unknown } | ((node: unknown) => void);
  }) => {
    const node = {
      measureLayout: (_host: unknown, cb: (x: number, y: number, width: number) => void) => {
        cb(0, hostState.measuredY, 320);
      },
    };
    if (typeof props.ref === "function") props.ref(node);
    else if (props.ref) props.ref.current = node;
    return <div data-style={props.style ? JSON.stringify(props.style) : undefined}>{props.children}</div>;
  },
}));

vi.mock("./ComposerPopoverHost", () => ({
  useComposerPopoverHost: () => ({
    hostRef: hostState.hostRef,
    setContent: (next: ReactNode) => {
      hostState.content = next;
    },
    layoutVersion: 0,
    popoverHeight: hostState.popoverHeight,
  }),
}));

import { ComposerPopoverAnchor } from "./ComposerPopoverAnchor.android";

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  hostState.content = null;
});

it("clamps Android popover host height to zero when anchor sits above the gap", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  hostState.measuredY = 2;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);

  await act(async () => {
    root.render(
      <ComposerPopoverAnchor>
        <span>menu</span>
      </ComposerPopoverAnchor>,
    );
  });

  const portalContainer = document.createElement("div");
  document.body.append(portalContainer);
  const portalRoot = createRoot(portalContainer);
  await act(async () => {
    portalRoot.render(<>{hostState.content}</>);
  });

  cleanup = () => {
    act(() => {
      portalRoot.unmount();
      root.unmount();
    });
    portalContainer.remove();
    container.remove();
  };

  const wrapper = portalContainer.firstElementChild as HTMLElement | null;
  const style = JSON.parse(wrapper?.dataset.style ?? "{}") as { height?: number };
  expect(style.height).toBe(0);
});
