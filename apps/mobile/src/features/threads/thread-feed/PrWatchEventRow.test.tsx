// @vitest-environment jsdom
import { parsePrWatchWake } from "@goat2/client";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("../thread-work-log", () => ({ ThreadDisclosureChevron: () => null }));
vi.mock("../../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("expo-haptics", () => ({ selectionAsync: async () => {} }));
vi.mock("react-native", () => ({
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Pressable: ({
    children,
    accessibilityLabel,
    accessibilityRole,
    accessibilityState,
    onPress,
  }: {
    children: ReactNode;
    accessibilityLabel?: string;
    accessibilityRole?: string;
    accessibilityState?: { expanded?: boolean };
    onPress: () => void;
  }) => (
    <button
      aria-label={accessibilityLabel}
      data-role={accessibilityRole}
      aria-expanded={accessibilityState?.expanded}
      onClick={onPress}
    >
      {children}
    </button>
  ),
}));
vi.mock("../../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));
import { PrWatchEventRow } from "./PrWatchEventRow";

const BATCH_NOTE =
  "Look into each item and act on it as your task requires. These PRs stay linked and watched, so do not link, watch, or list them again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch for each watched PR first so the thread returns to their inbox.";
const url = (n: number) => `https://github.com/goat-si/goat/pull/${n}`;
const merged = (n: number) => `Pull request #${n} (${url(n)}) was merged, so GOAT stopped watching it.`;
const update = (n: number, lines: string[]) =>
  `Update on pull request #${n} (${url(n)}), which GOAT is watching for you:\n${lines.join("\n")}`;
const batch = (parts: string[]) =>
  `Updates on ${parts.length} pull requests GOAT is watching for you, oldest first:\n\n${parts.join("\n\n")}\n\n${BATCH_NOTE}`;

function mount(text: string, expanded: boolean) {
  const onToggle = vi.fn();
  const onOpenLink = vi.fn();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  act(() =>
    root.render(
      <PrWatchEventRow
        wake={parsePrWatchWake(text)!}
        timestampLabel="12:02 AM"
        expanded={expanded}
        onToggle={onToggle}
        onOpenLink={onOpenLink}
        iconSubtleColor="#888"
      />,
    ),
  );
  return {
    container,
    onToggle,
    onOpenLink,
    [Symbol.dispose]: () => {
      act(() => root.unmount());
      container.remove();
    },
  };
}

describe("PrWatchEventRow", () => {
  it("shows a batch as one collapsed line with its time and toggles on tap", async () => {
    using view = mount(batch([4833, 4844, 4849, 4854].map(merged)), false);
    const row = view.container.querySelector<HTMLButtonElement>('button[data-role="button"]')!;
    expect(row.getAttribute("aria-expanded")).toBe("false");
    expect(view.container.textContent).toBe("4 PR updates · Merged #4833, #4844, #4849, #4854" + "12:02 AM");
    act(() => row.click());
    expect(view.onToggle).toHaveBeenCalledTimes(1);
  });

  it("opens to one link per pull request, without the instructions or the raw URLs", () => {
    using view = mount(batch([4833, 4844].map(merged)), true);
    const text = view.container.textContent ?? "";
    expect(text).toContain("#4833");
    expect(text).toContain("#4844");
    expect(text).not.toMatch(/Look into each item|hand the work back|https:|\(/);
    act(() =>
      view.container.querySelector<HTMLButtonElement>('[aria-label="Open pull request #4844"]')!.click(),
    );
    expect(view.onOpenLink).toHaveBeenCalledWith(url(4844));
  });

  it("lists failing checks with their links", () => {
    using view = mount(
      update(7, ["- Checks failed on abcdef1:", "  - Rust / test (required) https://github.com/goat-si/goat/actions/runs/1"]),
      true,
    );
    expect(view.container.textContent).toContain("Rust / test (required)");
    expect(view.container.textContent).toContain("abcdef1");
    act(() => view.container.querySelector<HTMLButtonElement>('[aria-label="Open link"]')!.click());
    expect(view.onOpenLink).toHaveBeenCalledWith("https://github.com/goat-si/goat/actions/runs/1");
  });
});
