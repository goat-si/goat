// @vitest-environment jsdom
// Issue #6233: a machine in a multi-machine fleet signs in to an account that holds an older fleet. The card keeps the
// fleet and names the way to keep it: the registered fleet ID, where to ask for the account's fleet registration to be
// reset, and signing in again afterwards. No link to a reset page the login service does not have.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { AccountMeshJoinPanel } from "./AccountMeshJoinPanel.tsx";
import { FLEET_RESET_HELP_URL, type CloudAccountMeshJoinInfo } from "./cloudAccountCodec.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];

beforeEach(() => setWebLocaleForTest("en"));

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function conflict(blocker: string): CloudAccountMeshJoinInfo {
  return {
    state: "conflict_non_solo",
    meshId: "mesh_mac_mini_fleet",
    targetMeshId: "mesh_old_macbook",
    requestId: null,
    queuedBy: null,
    fingerprint: null,
    expiresAt: null,
    memberCount: null,
    reason: null,
    blocker,
    canRetry: false,
    requiresSignIn: false,
    registrationPending: false,
  };
}

function mount(meshJoin: CloudAccountMeshJoinInfo) {
  const onRetrySignIn = vi.fn();
  const onCancel = vi.fn();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(
      <AccountMeshJoinPanel
        meshJoin={meshJoin}
        nowMs={0}
        onRetryStatus={() => {}}
        onRetrySignIn={onRetrySignIn}
        onCancel={onCancel}
      />,
    );
  });
  return { container, onRetrySignIn, onCancel };
}

describe("AccountMeshJoinPanel multi-machine fleet conflict (#6233)", () => {
  it("shows how to keep this fleet: the registered fleet, where to ask for the reset, and signing in again", () => {
    const { container, onRetrySignIn } = mount(conflict("multi_member_mesh"));
    const keep = container.querySelector("[data-mesh-join-keep-fleet]");
    expect(keep).not.toBeNull();
    expect(container.querySelector("[data-mesh-join-registered-fleet]")?.textContent).toBe("mesh_old_macbook");
    const ask = container.querySelector<HTMLAnchorElement>("a[data-mesh-join-request-reset]");
    expect(ask?.getAttribute("href")).toBe(FLEET_RESET_HELP_URL);
    expect(keep?.textContent).toMatch(/instead of deleting the account/i);
    expect(container.textContent).toMatch(/leave/i);
    expect(container.innerHTML).not.toContain("/reset");
    act(() => container.querySelector<HTMLButtonElement>("[data-mesh-join-retry-signin]")?.click());
    expect(onRetrySignIn).toHaveBeenCalledWith("google");
  });

  it("opens the reset request in the system browser through the desktop bridge", async () => {
    const openExternal = vi.fn(async (_url: string) => true);
    (window as { goat2Desktop?: unknown }).goat2Desktop = { openExternal };
    const { container } = mount(conflict("multi_member_mesh"));
    const ask = container.querySelector<HTMLAnchorElement>("a[data-mesh-join-request-reset]");
    const click = new MouseEvent("click", { bubbles: true, cancelable: true });
    await act(async () => {
      ask?.dispatchEvent(click);
    });
    expect(click.defaultPrevented).toBe(true);
    expect(openExternal.mock.calls).toEqual([[FLEET_RESET_HELP_URL]]);
  });

  it("keeps the other conflicts as they are", () => {
    const { container } = mount(conflict("paired_devices"));
    expect(container.querySelector('[data-auth-gate-mesh-join="conflict_non_solo"]')).not.toBeNull();
    expect(container.querySelector("[data-mesh-join-keep-fleet]")).toBeNull();
    expect(container.querySelector("[data-mesh-join-request-reset]")).toBeNull();
    expect(container.textContent).toMatch(/paired devices/i);
  });

  it("needs the registered fleet to offer the reset", () => {
    const { container } = mount({ ...conflict("multi_member_mesh"), targetMeshId: null });
    expect(container.querySelector("[data-mesh-join-keep-fleet]")).toBeNull();
  });

  it("tells a bound multi-machine fleet to leave, without reset or unbind advice", () => {
    const { container } = mount(conflict("multi_member_mesh_bound"));
    expect(container.querySelector("[data-mesh-join-keep-fleet]")).toBeNull();
    expect(container.querySelector("[data-mesh-join-retry-signin]")).toBeNull();
    expect(container.textContent).toMatch(/leave this fleet first/i);
    expect(container.textContent).not.toMatch(/unbind/i);
  });
});
