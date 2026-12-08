// @vitest-environment jsdom
import React, { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const pickerState = vi.hoisted(() => ({
  onValueChange: undefined as ((event: unknown, selected: Date) => void) | undefined,
  display: undefined as string | undefined,
}));

vi.mock("react-native", () => ({
  Platform: { OS: "android" },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  Text: ({ children, accessibilityRole }: { children?: ReactNode; accessibilityRole?: string }) => (
    <span role={accessibilityRole}>{children}</span>
  ),
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityState,
    accessibilityLabel,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityState?: { selected?: boolean };
    accessibilityLabel?: string;
  }) => (
    <button
      onClick={onPress}
      disabled={disabled}
      aria-pressed={accessibilityState?.selected}
      aria-label={accessibilityLabel}
    >
      {children}
    </button>
  ),
}));

vi.mock("@expo/ui/community/datetime-picker", () => ({
  DateTimePicker: (props: {
    display?: string;
    onValueChange?: (event: unknown, selected: Date) => void;
  }) => {
    pickerState.display = props.display;
    pickerState.onValueChange = props.onValueChange;
    return <div data-testid="date-time-picker" />;
  },
}));

vi.mock("@effect/atom-react", () => ({ useAtomValue: () => true }));
vi.mock("../../state/atom-registry", () => ({ appAtomRegistry: {} }));
vi.mock("../../state/entities", () => ({
  useThreadShell: () => ({
    id: "bot",
    projectId: "bot-project",
    modelSelection: { instanceId: "codex", model: "gpt-5" },
  }),
}));
vi.mock("../../state/server", () => ({
  serverEnvironment: {
    upsertScheduledTask: { label: "upsert", permissionAtom: () => "permission", run: vi.fn() },
  },
}));

import { MobileBotCheckInForm } from "./MobileBotCheckInForm";
import { MOBILE_CHECK_IN_DRAFT } from "./mobileCheckInDraft";

Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });

function CheckInForm() {
  const [draft, setDraft] = React.useState(MOBILE_CHECK_IN_DRAFT);
  return (
    <MobileBotCheckInForm
      environmentId={"env" as never}
      botThreadId={"bot" as never}
      tasks={[]}
      draft={draft}
      onDraftChange={setDraft}
    />
  );
}

describe("MobileBotCheckInForm (Android)", () => {
  let container: HTMLDivElement | null = null;
  let root: ReturnType<typeof createRoot> | null = null;

  afterEach(async () => {
    if (root) {
      await act(async () => root?.unmount());
      root = null;
    }
    container?.remove();
    container = null;
  });

  it("closes the Android time picker dialog on value change so it does not reopen on re-render", async () => {
    pickerState.onValueChange = undefined;
    pickerState.display = undefined;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => root?.render(<CheckInForm />));

    const openBtn = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "Check in on me",
    );
    await act(async () => openBtn?.click());

    const timeBtn = container.querySelector('button[aria-label="Check-in time, 09:00"]') as
      | HTMLButtonElement
      | null;
    expect(timeBtn).not.toBeNull();
    await act(async () => timeBtn?.click());

    expect(pickerState.display).toBe("default");
    expect(container.querySelector('[data-testid="date-time-picker"]')).not.toBeNull();

    const chosen = new Date();
    chosen.setHours(14, 30, 0, 0);
    await act(async () => pickerState.onValueChange?.({}, chosen));

    expect(container.querySelector('[data-testid="date-time-picker"]')).toBeNull();
    expect(container.querySelector('button[aria-label="Check-in time, 14:30"]')).not.toBeNull();
  });
});
