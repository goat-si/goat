// @vitest-environment jsdom
import { RuntimeRequestId } from "@goat2/contracts";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode; testID?: string }) => (
    <div data-testid={props.testID}>{props.children}</div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    accessibilityLabel?: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button
      type="button"
      data-testid={props.testID}
      aria-label={props.accessibilityLabel}
      disabled={props.disabled}
      onClick={props.onPress}
    >
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; testID?: string }) => (
    <span data-testid={props.testID}>{props.children}</span>
  ),
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (source: string, vars?: Record<string, unknown>) =>
    vars
      ? source.replace(/\{([a-zA-Z0-9_]+)\}/g, (match, key: string) =>
          vars[key] === undefined ? match : String(vars[key]),
        )
      : source,
}));

import {
  resolvePagedRequestSelection,
  stepPagedRequestId,
} from "../../state/pending-request-pager";
import { PendingRequestPagerBar } from "./PendingRequestPagerBar";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

describe("PendingRequestPagerBar & request paging state (U4)", () => {
  it("pages multiple pending requests in place and clamps smoothly when items resolve", () => {
    const items = [
      { requestId: RuntimeRequestId.make("req-1") },
      { requestId: RuntimeRequestId.make("req-2") },
      { requestId: RuntimeRequestId.make("req-3") },
    ];

    expect(resolvePagedRequestSelection(items, null)).toEqual({
      activeItem: items[0],
      index: 0,
      count: 3,
    });

    const nextId = stepPagedRequestId(items, null, 1);
    expect(nextId).toBe(items[1]?.requestId);
    expect(resolvePagedRequestSelection(items, nextId)).toEqual({
      activeItem: items[1],
      index: 1,
      count: 3,
    });

    // If item 0 resolves while viewing item 1, selection stays locked on item 1 (now index 0).
    const afterFirstResolved = items.slice(1);
    expect(resolvePagedRequestSelection(afterFirstResolved, nextId)).toEqual({
      activeItem: items[1],
      index: 0,
      count: 2,
    });

    // If the currently viewed item itself resolves, selection falls back smoothly to the new head.
    const afterViewedResolved = [items[2]!];
    expect(resolvePagedRequestSelection(afterViewedResolved, nextId)).toEqual({
      activeItem: items[2],
      index: 0,
      count: 1,
    });
  });

  it("hides when count <= 1 and renders 1 / N controls with boundary disabled states when count > 1", () => {
    const host = document.createElement("div");
    const root = createRoot(host);
    const onPrev = vi.fn();
    const onNext = vi.fn();

    act(() => {
      root.render(
        <PendingRequestPagerBar
          index={0}
          count={1}
          label="Pending approvals"
          onPrev={onPrev}
          onNext={onNext}
        />,
      );
    });
    expect(host.innerHTML).toBe("");

    act(() => {
      root.render(
        <PendingRequestPagerBar
          index={0}
          count={3}
          label="Pending approvals"
          onPrev={onPrev}
          onNext={onNext}
          testIDPrefix="approval-pager"
        />,
      );
    });

    expect(host.querySelector('[data-testid="approval-pager-counter"]')?.textContent).toBe("1 / 3");
    const prev = host.querySelector('[data-testid="approval-pager-prev"]') as HTMLButtonElement;
    const next = host.querySelector('[data-testid="approval-pager-next"]') as HTMLButtonElement;
    expect(prev.disabled).toBe(true);
    expect(next.disabled).toBe(false);

    act(() => {
      next.click();
    });
    expect(onNext).toHaveBeenCalledTimes(1);

    act(() => {
      root.render(
        <PendingRequestPagerBar
          index={2}
          count={3}
          label="Pending approvals"
          onPrev={onPrev}
          onNext={onNext}
          testIDPrefix="approval-pager"
        />,
      );
    });
    expect(host.querySelector('[data-testid="approval-pager-counter"]')?.textContent).toBe("3 / 3");
    expect((host.querySelector('[data-testid="approval-pager-prev"]') as HTMLButtonElement).disabled).toBe(
      false,
    );
    expect((host.querySelector('[data-testid="approval-pager-next"]') as HTMLButtonElement).disabled).toBe(
      true,
    );

    act(() => root.unmount());
  });
});
