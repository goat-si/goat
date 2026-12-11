// @vitest-environment jsdom
import { act, type ReactElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vite-plus/test";

type Props = Record<string, unknown> & { readonly children?: ReactNode };
type ListProps = {
  readonly data: ReadonlyArray<ReadonlyArray<string>>;
  readonly keyExtractor: (item: ReadonlyArray<string>, index: number) => string;
  readonly renderItem: (info: { item: ReadonlyArray<string>; index: number }) => ReactNode;
  readonly ListHeaderComponent?: ReactElement | null;
} & Record<string, unknown>;

// Like LegendList, mount only the rows inside the first window.
const WINDOW_ROWS = 20;
const harness = vi.hoisted(() => ({
  listProps: null as Record<string, unknown> | null,
  horizontalScroll: false,
  tableWidth: undefined as number | undefined,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  ScrollView: (props: Props) => {
    if (props.horizontal === true) harness.horizontalScroll = true;
    return <div>{props.children}</div>;
  },
  useWindowDimensions: () => ({ width: 390, height: 844 }),
  View: (props: Props & { style?: { width?: number } }) => {
    if (props.style?.width !== undefined && harness.tableWidth === undefined)
      harness.tableWidth = props.style.width;
    return <div>{props.children}</div>;
  },
}));
vi.mock("@legendapp/list/react-native", () => ({
  LegendList: (props: ListProps) => {
    harness.listProps = props;
    return (
      <div>
        {props.ListHeaderComponent}
        {props.data.slice(0, WINDOW_ROWS).map((item, index) => (
          <div key={props.keyExtractor(item, index)}>{props.renderItem({ item, index })}</div>
        ))}
      </div>
    );
  },
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: Props) => <span data-cell="">{props.children}</span>,
}));
vi.mock("../../native/NativeScrollViewMarker", () => ({
  NativeScrollView: (props: Props) => <div>{props.children}</div>,
}));
vi.mock("./FilePreviewFeedback", () => ({
  FilePreviewNotice: (props: Props) => <p data-notice="">{props.children}</p>,
}));

import { DelimitedFilePreview } from "./DelimitedFilePreview";

const COLUMNS = 30;
const ROWS = 100;
const table = {
  rows: Array.from({ length: ROWS }, (_, row) =>
    Array.from({ length: COLUMNS }, (_, column) => `r${row}c${column}`),
  ),
  truncated: true,
};

const container = document.createElement("div");
let root: ReturnType<typeof createRoot> | null = null;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  harness.listProps = null;
  harness.horizontalScroll = false;
  harness.tableWidth = undefined;
  root = createRoot(container);
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
});

it("mounts only the rows in the list window instead of every captured cell", () => {
  act(() => root?.render(<DelimitedFilePreview table={table} />));

  expect(container.querySelectorAll("[data-cell]")).toHaveLength(WINDOW_ROWS * COLUMNS);
  expect(container.textContent).toContain("r19c29");
  expect(container.textContent).not.toContain("r20c0");
  expect(harness.listProps?.recycleItems).toBe(true);
  expect(harness.listProps?.estimatedItemSize).toBe(38);
});

it("keeps the table scrolling sideways at the width of its columns, with the notice as the list header", () => {
  act(() => root?.render(<DelimitedFilePreview table={table} />));

  expect(harness.horizontalScroll).toBe(true);
  expect(harness.tableWidth).toBe(COLUMNS * 192);
  expect(harness.listProps?.ListHeaderComponent).toBeTruthy();
  expect(container.querySelector("[data-notice]")?.textContent).toContain("first 100 rows");
});

it("shows no notice for a complete table", () => {
  act(() => root?.render(<DelimitedFilePreview table={{ ...table, truncated: false }} />));

  expect(container.querySelector("[data-notice]")).toBeNull();
});
