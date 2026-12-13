// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ComputerUsePermissions } from "../../host/computerUsePermissions.ts";
import { ComputerUseSetupDialog, type ComputerUseSetupDialogProps } from "./ComputerUseSetupDialog.tsx";
import { IME_ESCAPE_SHAPES, imeEscape, plainEscape } from "../../test/imeKeyEvents.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const HELPER = "/Applications/GOAT 2 (Nightly).app/Contents/Helpers/GOAT 2 Computer Use (Nightly).app";
const perms = (accessibility: string, screenRecording: string, state = "permission_missing") =>
  ({
    platform: "macos",
    state,
    accessibility,
    screenRecording,
    nextStep: null,
    panes: { accessibility: { url: "x", name: "Accessibility" }, screenRecording: { url: "y", name: "Screen" } },
    checkedAt: 1,
    helperSource: "bundled",
    helperPath: HELPER,
    grantee: { name: "GOAT 2 Computer Use (Nightly)", bundleId: "si.goat.desktop.nightly.computer-use" },
  }) as unknown as ComputerUsePermissions;

let root: Root | null = null;
let host: HTMLDivElement | null = null;
afterEach(() => {
  if (root) act(() => root?.unmount());
  root = null;
  host?.remove();
  host = null;
});

function render(overrides: Partial<ComputerUseSetupDialogProps> = {}) {
  const props: ComputerUseSetupDialogProps = {
    open: true,
    onClose: vi.fn(),
    platform: "macos",
    permissions: perms("missing", "missing"),
    remoteLabel: null,
    lastPrompt: null,
    waitingPane: null,
    busyPane: null,
    error: null,
    onAllow: vi.fn(),
    onOpenInputMonitoring: vi.fn(),
    onCheckAgain: vi.fn(),
    onOpenGuide: vi.fn(),
    onCopy: vi.fn(),
    copiedId: null,
    ...overrides,
  };
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root?.render(<ComputerUseSetupDialog {...props} />));
  return { props, el: host };
}

const row = (el: HTMLElement, id: string) => el.querySelector<HTMLElement>(`[data-setup-row="${id}"]`);

describe("ComputerUseSetupDialog", () => {
  it("is an accessible modal with a tabular progress pill and one Allow per missing macOS grant", () => {
    const { el, props } = render();
    const dialog = el.querySelector('[role="dialog"]');
    expect(dialog?.getAttribute("aria-modal")).toBe("true");
    expect(el.querySelector("[data-setup-progress]")?.textContent).toBe("1 / 3 ready");
    expect(row(el, "helper")?.dataset["setupStatus"]).toBe("ready");
    const allowAccessibility = row(el, "accessibility")?.querySelector("button");
    expect(allowAccessibility?.textContent).toBe("Allow");
    act(() => allowAccessibility?.click());
    expect(props.onAllow).toHaveBeenCalledWith("accessibility");
    act(() => row(el, "screen_recording")?.querySelector("button")?.click());
    expect(props.onAllow).toHaveBeenLastCalledWith("screen-recording");
    expect(row(el, "escape_stop")?.textContent).toContain("Esc stop shortcut");
    expect(el.textContent).not.toContain("All set");
  });

  it("turns rows into Allowed checks, shows All set and Done, and closes on Escape", () => {
    const { el, props } = render({ permissions: perms("granted", "granted", "ready") });
    expect(row(el, "accessibility")?.querySelector("[data-setup-row-ready]")?.textContent).toBe("Allowed");
    expect(row(el, "accessibility")?.querySelector("button")).toBeNull();
    expect(el.querySelector("[data-setup-progress]")?.textContent).toBe("3 / 3 ready");
    expect(el.querySelector("[data-setup-all-set]")?.textContent).toBe("All set");
    expect(Array.from(el.querySelectorAll("footer button")).map((b) => b.textContent)).toEqual(["Done"]);
    act(() => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    expect(props.onClose).toHaveBeenCalledTimes(1);
  });

  it("explains a stale entry after Allow with copyable tccutil commands for the active helper bundle id", () => {
    const { el, props } = render({
      permissions: perms("missing", "granted"),
      lastPrompt: {
        outcome: "requested",
        bundleId: "si.goat.desktop.nightly.computer-use",
        helperPath: HELPER,
        accessibility: false,
        screenRecording: true,
        otherCopies: [],
      },
    });
    const recovery = el.querySelector<HTMLDetailsElement>("[data-setup-recovery]");
    expect(recovery?.dataset["setupRecovery"]).toBe("stale_entry");
    expect(recovery?.querySelector("summary")?.textContent).toBe("Still not turning on?");
    const commands = Array.from(el.querySelectorAll("[data-setup-reset-command] code")).map((c) => c.textContent);
    expect(commands).toEqual([
      "tccutil reset Accessibility si.goat.desktop.nightly.computer-use",
      "tccutil reset ScreenCapture si.goat.desktop.nightly.computer-use",
    ]);
    act(() => el.querySelector<HTMLButtonElement>("[data-setup-reset-command] button")?.click());
    expect(props.onCopy).toHaveBeenCalledWith("setup-reset-0", "tccutil reset Accessibility si.goat.desktop.nightly.computer-use");
  });

  it("names a standalone goat2-host and another copy of the helper", () => {
    const helperless = { ...perms("missing", "missing"), helperPath: undefined, helperSource: undefined } as unknown as ComputerUsePermissions;
    const standalone = render({ permissions: helperless, lastPrompt: { outcome: "no_helper", standaloneHost: true } });
    expect(row(standalone.el, "helper")?.dataset["setupStatus"]).toBe("blocked");
    expect(standalone.el.querySelector("[data-setup-cause]")?.getAttribute("data-setup-cause")).toBe("standalone_host");
    act(() => root?.unmount());
    root = null;
    host?.remove();
    const dup = render({
      lastPrompt: {
        outcome: "requested",
        bundleId: "si.goat.desktop.nightly.computer-use",
        helperPath: HELPER,
        accessibility: false,
        screenRecording: false,
        otherCopies: ["/Users/x/.goat2/computer-use-helper/GOAT Computer Use.app"],
      },
    });
    expect(dup.el.querySelector("[data-setup-cause]")?.getAttribute("data-setup-cause")).toBe("duplicate_copies");
    expect(dup.el.querySelector("[data-setup-other-copies]")?.textContent).toContain("GOAT Computer Use.app");
  });

  it("a parent re-render (a permissions poll with a new onClose) keeps keyboard focus where it is", () => {
    const { el, props } = render();
    const allowScreen = row(el, "screen_recording")?.querySelector("button");
    allowScreen?.focus();
    expect(document.activeElement).toBe(allowScreen);
    const nextClose = vi.fn();
    act(() => root?.render(<ComputerUseSetupDialog {...props} onClose={nextClose} permissions={perms("missing", "missing")} />));
    expect(document.activeElement).toBe(allowScreen);
    act(() => window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })));
    expect(nextClose).toHaveBeenCalledTimes(1);
    expect(props.onClose).not.toHaveBeenCalled();
  });

  it("another Mac: read-only rows pending there, no local buttons and no recovery", () => {
    const { el } = render({ remoteLabel: "Studio" });
    expect(el.textContent).toContain("These are allowed at Studio's screen.");
    expect(row(el, "accessibility")?.querySelector("button")).toBeNull();
    expect(row(el, "accessibility")?.textContent).toContain("Pending on Studio");
    expect(el.querySelector("[data-setup-recovery]")).toBeNull();
  });

  it("Linux: platform readiness rows with Check again", () => {
    const { el, props } = render({
      platform: "linux",
      permissions: { platform: "linux", state: "permission_missing", accessibility: "missing", screenRecording: "granted", nextStep: null, panes: {}, checkedAt: 1 } as unknown as ComputerUsePermissions,
    });
    const atspi = row(el, "atspi");
    expect(atspi?.dataset["setupStatus"]).toBe("pending");
    act(() => atspi?.querySelector("button")?.click());
    expect(props.onCheckAgain).toHaveBeenCalled();
  });

  it("shows macOS 27.0-27.2 Device Control and Data Access pane guidance when reported by host", () => {
    const mac270 = {
      ...perms("missing", "granted"),
      panes: {
        accessibility: { url: "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility", name: "Device Control and Data Access" },
        screenRecording: { url: "y", name: "Screen Recording" },
      },
    } as unknown as ComputerUsePermissions;
    const { el } = render({ permissions: mac270 });
    const acc = row(el, "accessibility");
    expect(acc?.textContent).toContain("Device Control and Data Access");
    expect(acc?.textContent).toContain("GOAT 2 Computer Use (Nightly)");
  });

  it("shows macOS 27.3+ System & App Protection Override pane and manual + guidance when reported by host", () => {
    const mac273 = {
      ...perms("missing", "granted"),
      panes: {
        accessibility: { url: "x-apple.systempreferences:com.apple.preference.security", name: "System & App Protection Override" },
        screenRecording: { url: "y", name: "Screen Recording" },
      },
    } as unknown as ComputerUsePermissions;
    const { el } = render({ permissions: mac273 });
    const acc = row(el, "accessibility");
    expect(acc?.textContent).toContain("System & App Protection Override");
    expect(acc?.textContent).toContain("+");
  });
});


describe("setup checklist and IME composition (issue 5566)", () => {
  it("stays open for an IME composition's Escape and closes on a plain one", () => {
    const { props } = render({ permissions: perms("granted", "granted", "ready") });
    for (const shape of IME_ESCAPE_SHAPES) act(() => window.dispatchEvent(imeEscape(shape)));
    expect(props.onClose).not.toHaveBeenCalled();
    act(() => window.dispatchEvent(plainEscape()));
    expect(props.onClose).toHaveBeenCalledTimes(1);
  });
});
