// @vitest-environment jsdom
import { act, createRef, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  StyleSheet: {
    flatten: (styles: ReadonlyArray<object | undefined>) => Object.assign({}, ...styles),
  },
  Text: (props: {
    readonly children?: ReactNode;
    readonly selectable?: boolean;
    readonly onSelectionChange?: unknown;
  }) => (
    <span
      data-selectable={props.selectable === undefined ? "unset" : String(props.selectable)}
      data-has-selection-cb={props.onSelectionChange ? "yes" : "no"}
    >
      {props.children}
    </span>
  ),
}));
vi.mock("./GoatSourceTextNativeComponent", () => ({ default: () => null }));
vi.mock("./GoatSourceTextRunNativeComponent", () => ({ default: () => null }));

import { SourceText } from "./SourceText";

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
});

it("defaults root SourceText to selectable on Android while leaving nested runs unforced and stripping onSelectionChange", async () => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const ref = createRef<never>();
  await act(async () => {
    root.render(
      <SourceText nativeTextRef={ref} onSelectionChange={() => {}}>
        <SourceText style={{ color: "#ff0000" }}>const</SourceText>
        {" x = 1"}
      </SourceText>,
    );
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };

  const spans = container.querySelectorAll("span");
  expect(spans).toHaveLength(2);
  expect(spans[0]?.dataset.selectable).toBe("true");
  expect(spans[0]?.dataset.hasSelectionCb).toBe("no");
  expect(spans[1]?.dataset.selectable).toBe("unset");
  expect(container.textContent).toBe("const x = 1");
});
