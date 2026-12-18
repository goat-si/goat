// @vitest-environment jsdom
// Wave 6A Bundle D7: thread groups keep one raised card per group; members are flat rows and the
// Board action rests borderless, with the existing filled state when the board is open (PHIL-01).
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  View: (props: { children?: ReactNode; testID?: string; className?: string }) => (
    <div data-testid={props.testID} className={props.className}>
      {props.children}
    </div>
  ),
  Pressable: (props: {
    children?: ReactNode;
    testID?: string;
    className?: string;
    onPress?: () => void;
  }) => (
    <button type="button" data-testid={props.testID} className={props.className} onClick={props.onPress}>
      {props.children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: (props: { name: string }) => <span data-symbol={props.name} />,
}));
vi.mock("../../components/ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; className?: string }) => (
    <span className={props.className}>{props.children}</span>
  ),
}));
vi.mock("../../i18n/safeGT", () => ({
  useSafeGT: () => (text: string, vars?: Record<string, string | number>) =>
    vars ? text.replace(/\{(\w+)\}/g, (_, key: string) => String(vars[key] ?? "")) : text,
}));

import { MobileThreadGroupsSection } from "./MobileThreadGroupsSection";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function classTokens(node: Element | null): string[] {
  return (node?.getAttribute("class") ?? "").split(/\s+/).filter(Boolean);
}

it("keeps one raised group card with flat member rows and a borderless Board action (PHIL-01)", () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  act(() => {
    root.render(
      <MobileThreadGroupsSection
        groups={[
          {
            groupId: "g1",
            ownerMachine: "mac",
            title: "Release",
            members: [
              { machineId: "mac", threadId: "t1", role: "lead" },
              { machineId: "mac", threadId: "t2", role: "worker" },
            ],
          },
        ]}
        cards={[
          { id: "t1", title: "Plan release", status: "running" },
          { id: "t2", title: "Run checks", status: "idle" },
        ]}
        onOpenThread={vi.fn()}
        onForceStop={vi.fn()}
      />,
    );
  });

  for (const id of ["t1", "t2"]) {
    const member = host.querySelector('[data-testid="mobile-thread-group-member-' + id + '"]');
    expect(member).not.toBeNull();
    expect(classTokens(member)).not.toContain("bg-grouped-card");
    expect(classTokens(member).some((token) => token.startsWith("rounded"))).toBe(false);
  }

  const board = host.querySelector('[data-testid="mobile-thread-group-board-btn-g1"]');
  expect(classTokens(board)).not.toContain("border");
  expect(classTokens(board)).not.toContain("bg-grouped-card");

  act(() => (board as HTMLButtonElement).click());
  // The open board keeps its single filled state, and its Force stop action is not a bordered pill.
  expect(classTokens(board)).toContain("bg-foreground");
  const forceStop = host.querySelector('[data-testid="mobile-thread-group-force-stop-t1"]');
  expect(forceStop).not.toBeNull();
  expect(classTokens(forceStop)).not.toContain("border");

  act(() => root.unmount());
});
