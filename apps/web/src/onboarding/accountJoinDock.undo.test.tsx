// @vitest-environment jsdom
// A denial made by accident can be taken back for ten seconds, and the computer can then ask again (issue #7089).
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { accountHost, FINGERPRINT, hostClient, liveAccount, mount, NOW_MS, resetRecoveryStores, signedInAccount, tick, type AccountHost } from "../test/accountRecoveryKit.tsx";
import { AccountJoinDock } from "./AccountJoinDock.tsx";
import { approvalSlotRef } from "./approvalSlot.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const REQUEST = {
  id: "8D65 E213", fingerprint: FINGERPRINT, name: "New Laptop", nodeId: "node_new", email: "owner@example.com",
  requestedAt: "2026-12-24T03:00:00Z", expiresAt: "2026-12-25T03:00:00Z",
};
const DENIED = { id: REQUEST.id, fingerprint: FINGERPRINT, name: REQUEST.name, deniedUntilMs: NOW_MS + 900_000, strikes: 1 };
let ui: ReturnType<typeof mount>;

beforeEach(() => {
  vi.useFakeTimers({ now: NOW_MS });
  localStorage.clear();
  setWebLocaleForTest("ko");
});
afterEach(async () => {
  ui.unmount();
  await resetRecoveryStores();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
  vi.useRealTimers();
});

async function deny(routes: AccountHost["routes"]) {
  const host = accountHost(routes);
  liveAccount(host, signedInAccount());
  const { client, fake } = hostClient();
  ui = mount(<AccountJoinDock />, client, fake);
  await tick(50);
  act(() => fake.serveAccountJoinApprovals([REQUEST]));
  await tick(50);
  await ui.click('[data-admission-action="deny"]');
  await tick(50);
  return { host, fake };
}

describe("undoing a denial", () => {
  it("shows how long the block lasts, closes after ten seconds and waits while held", async () => {
    await deny({ denied: () => [200, { denied: [DENIED] }] });
    expect(ui.find("[data-join-undo]")?.textContent).toBe("New Laptop 차단됨 (15분)되돌리기");
    act(() => void ui.find("[data-join-undo-action]")?.focus());
    await tick(20_000);
    expect(ui.find("[data-join-undo]")).not.toBeNull();
    act(() => void ui.find("[data-join-undo-action]")?.blur());
    await tick(9_900);
    expect(ui.find("[data-join-undo]")).not.toBeNull();
    await tick(200);
    expect(ui.find("[data-account-join-dock]")).toBeNull();
  });

  it("does not stay forever when a dialog takes the dock over while it is held", async () => {
    await deny({ denied: () => [200, { denied: [DENIED] }] });
    act(() => void ui.find("[data-join-undo-action]")?.focus());
    const place = document.body.appendChild(document.createElement("div"));
    let leave: (() => void) | undefined;
    act(() => { leave = approvalSlotRef(place); });
    expect(place.querySelector("[data-join-undo]")).not.toBeNull();
    await tick(10_100);
    expect(place.querySelector("[data-join-undo]")).toBeNull();
    act(() => leave?.());
    place.remove();
  });

  it("lifts the block, and the same computer's next request can be answered", async () => {
    const { host, fake } = await deny({ denied: () => [200, { denied: [DENIED] }], "denied/clear": () => [200, { cleared: true }] });
    await ui.click('[data-join-undo-action="undo"]');
    expect(host.to("denied/clear")).toEqual([{ id: FINGERPRINT }]);
    expect(ui.find("[data-join-undo]")?.getAttribute("data-state")).toBe("undone");
    act(() => fake.serveAccountJoinApprovals([REQUEST]));
    await tick(50);
    expect(ui.find<HTMLButtonElement>('[data-admission-action="allow"]')?.disabled).toBe(false);
  });

  it("lets the computer be answered again when the block ended elsewhere", async () => {
    const { fake } = await deny({ denied: () => [200, { denied: [DENIED] }] });
    await tick(11_000);
    act(() => fake.serveAccountJoinApprovals([REQUEST]));
    await tick(50);
    expect(ui.find<HTMLButtonElement>('[data-admission-action="allow"]')?.disabled).toBe(false);
    expect(ui.find<HTMLButtonElement>('[data-admission-action="deny"]')?.disabled).toBe(false);
  });

  it("says when it could not, and stays", async () => {
    await deny({ denied: () => [200, { denied: [DENIED] }], "denied/clear": () => [503, {}] });
    await ui.click('[data-join-undo-action="undo"]');
    await tick(30_000);
    expect(ui.find('[data-join-undo] [role="alert"]')).not.toBeNull();
    await ui.click('[data-join-undo-action="close"]');
    expect(ui.find("[data-join-undo]")).toBeNull();
  });

  it("offers nothing where the host cannot take it back", async () => {
    await deny({});
    expect(ui.find("[data-join-undo]")).toBeNull();
    ui.unmount();
    await deny({ denied: () => [200, { denied: [] }] });
    expect(ui.find("[data-join-undo]")).toBeNull();
  });
});

describe("the displaced notice in the corner", () => {
  it("shows once per reset and stays closed", async () => {
    const host = accountHost({});
    liveAccount(host, signedInAccount({ fleetResetDisplaced: { displacedAtMs: 5, actorNodeName: "" } }));
    const { client, fake } = hostClient();
    ui = mount(<AccountJoinDock />, client, fake);
    await tick(50);
    await ui.click("[data-fleet-reset-displaced-dismiss]");
    expect(ui.find("[data-fleet-reset-displaced]")).toBeNull();
    ui.unmount();
    ui = mount(<AccountJoinDock />, client, fake);
    await tick(50);
    expect(ui.find("[data-fleet-reset-displaced]")).toBeNull();
  });
});
