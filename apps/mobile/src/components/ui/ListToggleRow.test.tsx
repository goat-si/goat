import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

const switchProps = vi.hoisted(() => ({
  latest: null as {
    readonly value: boolean;
    readonly onValueChange: (value: boolean) => void;
  } | null,
}));

vi.mock("react-native", () => ({
  Pressable: (props: {
    readonly children?: ReactNode;
    readonly accessibilityLabel?: string;
    readonly onPress: () => void;
  }) => (
    <button aria-label={props.accessibilityLabel} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("./AppText", () => ({ AppText: (props: { children?: ReactNode }) => props.children }));
vi.mock("./ListRowLayout", () => ({
  ListRowLayout: (props: { accessory?: ReactNode }) => props.accessory,
}));
vi.mock("./ThemedSwitch", () => ({
  ThemedSwitch: (props: { value: boolean; onValueChange: (value: boolean) => void }) => {
    switchProps.latest = props;
    return null;
  },
}));

import { ListToggleRow } from "./ListToggleRow";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((settle) => {
    resolve = settle;
  });
  return { promise, resolve };
}

function renderSwitchRow(value: boolean, onValueChange: (value: boolean) => unknown) {
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = (next: boolean) =>
    act(() =>
      root.render(<ListToggleRow label="Remember" value={next} onValueChange={onValueChange} />),
    );
  render(value);
  return { render, unmount: () => act(() => root.unmount()) };
}

it("flips a switch at once while its save is in flight and drops repeat toggles", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const save = deferred<{ readonly _tag: "Failure" }>();
  const calls: boolean[] = [];
  const row = renderSwitchRow(false, (value) => {
    calls.push(value);
    return save.promise;
  });
  try {
    act(() => switchProps.latest?.onValueChange(true));
    expect(switchProps.latest?.value).toBe(true);

    act(() => switchProps.latest?.onValueChange(false));
    expect(calls).toEqual([true]);

    // A failed save puts the switch back on the stored value.
    await act(async () => save.resolve({ _tag: "Failure" }));
    expect(switchProps.latest?.value).toBe(false);
  } finally {
    row.unmount();
    vi.unstubAllGlobals();
  }
});

it("keeps a saved switch on until the stored value arrives, and falls back when it never does", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  const saves = [deferred<boolean>(), deferred<boolean>()];
  let call = 0;
  const row = renderSwitchRow(false, () => saves[call++]!.promise);
  try {
    act(() => switchProps.latest?.onValueChange(true));
    await act(async () => saves[0]!.resolve(true));
    expect(switchProps.latest?.value).toBe(true);
    row.render(true);
    expect(switchProps.latest?.value).toBe(true);

    // A host that accepts the save but keeps the old value is shown as it is.
    act(() => switchProps.latest?.onValueChange(false));
    await act(async () => saves[1]!.resolve(true));
    expect(switchProps.latest?.value).toBe(false);
    act(() => {
      vi.advanceTimersByTime(2_000);
    });
    expect(switchProps.latest?.value).toBe(true);
  } finally {
    row.unmount();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it("sets a mixed row on, then off when an older environment drops it", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  const saves: boolean[] = [];
  try {
    // The older environment dropped the unknown key, so the row stays mixed after every save.
    act(() =>
      root.render(
        <ListToggleRow
          label="Clone into host folders"
          value={null}
          onValueChange={(value) => saves.push(value)}
        />,
      ),
    );
    const button = () => container.querySelector("button")!;

    act(() => button().click());
    const offer = { text: button().textContent, label: button().getAttribute("aria-label") };
    act(() => button().click());

    expect(saves).toEqual([true, false]);
    expect(offer).toEqual({
      text: "Mixed · Set off",
      label: "Set Clone into host folders off for selected environments",
    });
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
