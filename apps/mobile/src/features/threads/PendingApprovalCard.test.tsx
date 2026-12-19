// @vitest-environment jsdom
import { RuntimeRequestId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

import type { PendingApproval } from "../../lib/threadActivity";
import { PendingApprovalCard } from "./PendingApprovalCard";

vi.mock("react-native-reanimated", () => ({
  default: {
    View: ({ children, ...props }: { children?: ReactNode }) => <div {...props}>{children}</div>,
  },
}));

vi.mock("react-native", () => ({
  Pressable: ({ children, onPress }: { children?: ReactNode; onPress?: () => void }) => (
    <button type="button" onClick={onPress}>
      {children}
    </button>
  ),
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span>,
}));

vi.mock("../../components/ui/AppSymbol", () => ({
  SymbolView: ({ name }: { name: string }) => <span data-symbol={name} />,
}));

vi.mock("../../components/ui/Button", () => ({
  Button: ({
    label,
    disabled,
    onPress,
  }: {
    label: string;
    disabled?: boolean;
    onPress?: () => void;
  }) => (
    <button type="button" disabled={disabled} onClick={onPress}>
      {label}
    </button>
  ),
}));

const baseApproval = (overrides: Partial<PendingApproval> = {}): PendingApproval => ({
  requestId: RuntimeRequestId.make("req-1"),
  requestKind: "permission",
  createdAt: "2026-12-06T12:00:00.000Z",
  responseCapability: "live",
  ...overrides,
});

describe("PendingApprovalCard parity (B-F10)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    (globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT: boolean }).IS_REACT_ACT_ENVIRONMENT =
      true;
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => {
      root.unmount();
    });
    container.remove();
  });

  const renderCard = async (
    approval: PendingApproval,
    onRespond = vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => {}),
  ) => {
    await act(async () => {
      root.render(
        <PendingApprovalCard
          canOperateThread
          approval={approval}
          respondingApprovalId={null}
          onRespond={onRespond}
        />,
      );
    });
    return onRespond;
  };

  const buttonLabels = () =>
    Array.from(container.querySelectorAll("button")).map((b) => b.textContent?.trim());

  const clickButton = async (label: string) => {
    const target = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent?.trim() === label,
    );
    expect(target, `button "${label}" should exist`).toBeDefined();
    await act(async () => {
      target?.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
  };

  it("turns into a closed notice without buttons when another reply won (first reply wins, Part 7-02)", async () => {
    const closed = AsyncResult.failure(
      Cause.fail({ _tag: "Goat2CommandError", code: "not_found", reason: "request_not_found", message: "request is not open" }),
    );
    const onRespond = vi.fn<(...args: unknown[]) => Promise<unknown>>(async () => closed);
    await renderCard(baseApproval({ requestKind: "command", detail: "rm -rf build" }), onRespond);
    await clickButton("Allow once");
    expect(onRespond).toHaveBeenCalledOnce();
    expect(container.textContent).toContain("This request is no longer open");
    expect(container.textContent).toContain("Another device may have answered it");
    expect(buttonLabels()).toEqual([]);
  });

  it("keeps its buttons after any other failure", async () => {
    const onRespond = vi.fn<(...args: unknown[]) => Promise<unknown>>(async () =>
      AsyncResult.failure(Cause.fail(new Error("offline"))),
    );
    await renderCard(baseApproval({ requestKind: "command" }), onRespond);
    await clickButton("Allow once");
    expect(container.textContent).not.toContain("no longer open");
    expect(buttonLabels()).toContain("Allow once");
  });

  it("renders RequestKind::Signin with Continue / Cancel even when options are omitted", async () => {
    const onRespond = await renderCard(
      baseApproval({
        requestId: RuntimeRequestId.make("req-signin"),
        appName: "Sign in",
        detail: "Sign in to GitHub to continue",
        reason: "OAuth token expired",
      }),
    );

    expect(container.textContent).toContain("Sign-in required");
    expect(container.textContent).toContain("Sign in to GitHub to continue");
    expect(buttonLabels()).toEqual(["Continue", "Cancel"]);
    expect(buttonLabels()).not.toContain("Allow session");
    expect(buttonLabels()).not.toContain("Decline");

    await clickButton("Continue");
    expect(onRespond).toHaveBeenLastCalledWith(RuntimeRequestId.make("req-signin"), "accept");
    await clickButton("Cancel");
    expect(onRespond).toHaveBeenLastCalledWith(RuntimeRequestId.make("req-signin"), "cancel");
  });

  it("renders CUA computerUseApp, pause resume, and permission asks with clear context and safe options", async () => {
    const onResume = await renderCard(
      baseApproval({
        requestId: RuntimeRequestId.make("cua_pause_1"),
        appName: "Computer use paused",
        detail: "Paused, you used the screen",
        reason: "GOAT stopped sending input when you moved the mouse.",
      }),
    );
    expect(container.textContent).toContain("Computer use paused");
    expect(buttonLabels()).toEqual(["Resume", "Keep paused"]);
    expect(buttonLabels()).not.toContain("Allow session");
    await clickButton("Resume");
    expect(onResume).toHaveBeenLastCalledWith(RuntimeRequestId.make("cua_pause_1"), "accept");
    await clickButton("Keep paused");
    expect(onResume).toHaveBeenLastCalledWith(RuntimeRequestId.make("cua_pause_1"), "decline");

    const onPerm = await renderCard(
      baseApproval({
        requestId: RuntimeRequestId.make("cua_perm_1"),
        appName: "Computer use permission",
        detail: "Grant Accessibility and Screen Recording permissions",
      }),
    );
    expect(container.textContent).toContain("Computer use permission");
    expect(buttonLabels()).toEqual(["Check again", "Not now"]);
    expect(buttonLabels()).not.toContain("Allow session");
    await clickButton("Check again");
    expect(onPerm).toHaveBeenLastCalledWith(RuntimeRequestId.make("cua_perm_1"), "accept");
    await clickButton("Not now");
    expect(onPerm).toHaveBeenLastCalledWith(RuntimeRequestId.make("cua_perm_1"), "cancel");

    await renderCard(
      baseApproval({
        requestId: RuntimeRequestId.make("cua_perm_text"),
        appName: "Computer use",
        detail: "The helper did not respond while checking Wayland portal access",
      }),
    );
    expect(container.textContent).toContain("Permission required");
    expect(buttonLabels()).toEqual(["Check again", "Not now"]);

    await renderCard(
      baseApproval({
        requestId: RuntimeRequestId.make("cua_app_1"),
        appName: "Computer use: Safari",
        detail: "Allow computer use for Safari",
        options: [
          { decision: "accept", label: "Allow once" },
          { decision: "decline", label: "Decline" },
        ],
      }),
    );
    expect(container.textContent).toContain("Computer use approval");
    expect(container.textContent).toContain("Safari");
    expect(buttonLabels()).toEqual(["Allow once", "Decline"]);
  });

  it("preserves default Allow once / Allow session / Decline options for generic approvals", async () => {
    await renderCard(
      baseApproval({
        requestId: RuntimeRequestId.make("req-cmd-1"),
        requestKind: "command",
        detail: "npm test",
      }),
    );
    expect(container.textContent).toContain("Approval needed");
    expect(buttonLabels()).toEqual(["Allow once", "Allow session", "Decline"]);
  });
});
