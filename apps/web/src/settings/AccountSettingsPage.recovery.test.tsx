// @vitest-environment jsdom
// Settings > Account around a computer change (issue #7089): the warning before signing out, the replacement and its end.
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { accountHost, FINGERPRINT, hostClient, hubStatus, INVITE, liveAccount, machine, mount, NOW_MS, resetRecoveryStores, signedInAccount, tick, type AccountHost } from "../test/accountRecoveryKit.tsx";
import type { CloudAccountStatusPayload } from "../auth/cloudAccountCodec.ts";
import { AccountSettingsMain } from "./AccountSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let ui: ReturnType<typeof mount>;
const LOCAL = machine("new", "New Mac", false);
const OLD = machine("old", "Old Mac");
const THIRD = machine("third", "Studio");
const fleetOf = (hub: string | null, ...machines: FleetSnapshot["machines"]): FleetSnapshot => ({ machines, ...(hub ? { home: { nodeId: hub, voterCount: 1 } } : {}) });
const status = (phase: string | null, extra: object = {}) => ({
  active: false, phase, targetNodeId: "new", currentHubNodeId: "new", replacingNodeId: "old", canRetirePrevious: false, error: null, ...extra,
});

beforeEach(() => {
  vi.useFakeTimers({ now: NOW_MS });
  localStorage.clear();
  setWebLocaleForTest("en");
});
afterEach(async () => {
  ui.unmount();
  await resetRecoveryStores();
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
  vi.useRealTimers();
});

async function show(fleet: FleetSnapshot | null, routes: AccountHost["routes"] = {}, account: Partial<CloudAccountStatusPayload> = {}) {
  const host = accountHost({ logout: () => [200, { authenticated: false }], ...routes });
  liveAccount(host, signedInAccount(account));
  const { client, fake, report } = hostClient(fleet);
  const createInvite = vi.spyOn(client, "machineInviteCreate").mockResolvedValue({
    ok: true, value: { token: INVITE, relay: "https://relay.example", expiresAt: new Date(NOW_MS + 600_000).toISOString() },
  });
  ui = mount(<AccountSettingsMain cloudAuthEnabled />, client, fake);
  await tick();
  return { host, createInvite, report };
}

const dialog = () => ui.find("[data-recovery-dialog]")?.getAttribute("data-recovery-dialog") ?? null;

describe("signing out", () => {
  it("warns on the last online computer and offers the replacement first", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(true);
    const { host, createInvite } = await show(fleetOf(null, LOCAL));
    await ui.click("[data-account-sign-out]");
    expect(dialog()).toBe("sign-out-guard");
    expect(ui.find('[data-sign-out-reason="approver"]')).not.toBeNull();
    expect(ui.find('[data-sign-out-reason="hub"]')).toBeNull();
    expect(host.to("logout")).toHaveLength(0);
    await ui.click("[data-sign-out-replace]");
    expect(dialog()).toBe("replace-computer");
    expect(createInvite).toHaveBeenCalledOnce();
    expect(confirm).not.toHaveBeenCalled();
  });

  it("warns on the Hub although other computers are online, and still signs out when told to", async () => {
    const { host } = await show(fleetOf("new", LOCAL, OLD));
    await ui.click("[data-account-sign-out]");
    expect(ui.find('[data-sign-out-reason="hub"]')).not.toBeNull();
    expect(ui.find('[data-sign-out-reason="approver"]')).toBeNull();
    await ui.click("[data-sign-out-anyway]");
    expect(host.to("logout")).toHaveLength(1);
    expect(dialog()).toBeNull();
  });

  it("says that it cannot tell while the fleet is unknown", async () => {
    await show(null);
    await ui.click("[data-account-sign-out]");
    expect(dialog()).toBe("sign-out-guard");
    expect(ui.find('[data-sign-out-reason="unknown"]')).not.toBeNull();
    expect(ui.find('[data-sign-out-reason="hub"]'), "no Hub on either side is not this computer being the Hub").toBeNull();
  });

  it("warns while the Hub is still on its way to the other computer", async () => {
    const { report } = await show(fleetOf("old", LOCAL, OLD));
    await report(fleetOf("old", LOCAL, OLD), hubStatus(null));
    await ui.click("[data-account-sign-out]");
    expect(ui.find('[data-sign-out-reason="moving"]')).not.toBeNull();
  });

  it("warns while the Hub is named on the other computer but does not answer there", async () => {
    const { report } = await show(fleetOf("old", LOCAL, OLD));
    await report(fleetOf("old", LOCAL, OLD), hubStatus("old", "unavailable"));
    await ui.click("[data-account-sign-out]");
    expect(ui.find('[data-sign-out-reason="unconfirmed"]')).not.toBeNull();
  });

  it("warns when the shared record would lose its majority", async () => {
    const voters = (...ids: string[]) => ({ ...fleetOf("old", LOCAL, OLD), controlPlane: { state: "healthy", homeNodeId: "old", voterNodeIds: ids } }) as FleetSnapshot;
    const { report } = await show(voters("new", "old"));
    await report(voters("new", "old"), hubStatus("old"));
    await ui.click("[data-account-sign-out]");
    expect(ui.find('[data-sign-out-reason="record"]')).not.toBeNull();
  });

  it("keeps the plain question while another computer can approve", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    await show(fleetOf("old", LOCAL, OLD));
    await ui.click("[data-account-sign-out]");
    expect(dialog()).toBeNull();
    expect(confirm).toHaveBeenCalledOnce();
  });
});

describe("replacing this computer", () => {
  it("shows one fresh code with its QR and forgets it on close", async () => {
    const { createInvite } = await show(fleetOf(null, LOCAL));
    await ui.click("[data-account-replace-computer]");
    expect(ui.find("[data-replace-wizard-token]")?.textContent).toBe(INVITE);
    expect(ui.find("[data-replace-wizard-qr] svg")).not.toBeNull();
    expect(ui.text()).toContain("Make this computer my main Hub");
    await tick(601_000);
    expect(ui.find("[data-replace-wizard-token]"), "a code that ran out is not shown").toBeNull();
    await ui.click("[data-replace-wizard-renew]");
    expect(createInvite).toHaveBeenCalledTimes(2);
    await ui.click("[data-replace-wizard-done]");
    expect(ui.container.innerHTML).not.toContain(INVITE);
  });
});

describe("taking another computer's place", () => {
  it("names the Hub computer when this one takes over", async () => {
    vi.spyOn(window, "confirm").mockReturnValue(true);
    const { host } = await show(fleetOf("old", LOCAL, OLD), {
      "replace-device/status": () => [200, status(null, { replacingNodeId: null })],
      "replace-device/arm": () => [200, status("armed", { active: true })],
    });
    await ui.click("[data-account-move-hub]");
    expect(host.to("replace-device/arm")).toEqual([{ preferMakeHub: true, replacingNodeId: "old", expectedPreviousHubNodeId: "old" }]);
    expect(ui.find('[data-replace-progress="armed"]')).not.toBeNull();
  });

  it("follows a move the host calls inactive, and the late permission to retire", async () => {
    const answers = [status("replicating_copy"), status("switching_hub"), status("completed"), status("completed", { canRetirePrevious: true })];
    const { host } = await show(fleetOf("new", LOCAL, OLD, THIRD), { "replace-device/status": () => [200, answers.length > 1 ? answers.shift() : answers[0]] });
    expect(ui.find('[data-replace-step="replicating_copy"]')?.getAttribute("data-state")).toBe("current");
    await tick(2000);
    expect(ui.find('[data-replace-step="replicating_copy"]')?.getAttribute("data-state")).toBe("done");
    await tick(2000);
    expect(ui.find('[data-replace-progress="completed"]')).not.toBeNull();
    expect(ui.find("[data-replace-retire]")).toBeNull();
    await tick(10_000);
    expect(ui.find("[data-replace-retire]")?.getAttribute("data-replace-retire")).toBe("old");
    const reads = host.to("replace-device/status").length;
    await tick(60_000);
    expect(host.to("replace-device/status"), "nothing left to follow").toHaveLength(reads);
  });

  it("asks which computer was replaced when the request could not name it", async () => {
    const { host } = await show(fleetOf("new", LOCAL, OLD), {
      "replace-device/status": () => [200, status("completed", { replacingNodeId: null })],
      "replace-device/arm": () => [200, status("completed", { canRetirePrevious: true })],
    });
    expect(ui.find("[data-replace-retire]")).toBeNull();
    await ui.click("[data-replace-name-old]");
    expect(host.to("replace-device/arm")).toEqual([{ preferMakeHub: false, replacingNodeId: "old", expectedPreviousHubNodeId: "old" }]);
    expect(ui.find("[data-replace-retire]")).not.toBeNull();
  });

  it("lets the host look again after a warning, and does not remove on an old answer", async () => {
    const warned = status("completed", { error: "Chat channels still connect through the replaced computer." });
    const { host } = await show(fleetOf("new", LOCAL, OLD), {
      "replace-device/status": () => [200, warned],
      "replace-device/arm": () => [200, status("completed", { canRetirePrevious: true })],
    });
    expect(ui.find("[data-replace-retire]")).toBeNull();
    await ui.click("[data-replace-check]");
    expect(host.to("replace-device/arm")).toEqual([{ preferMakeHub: false, replacingNodeId: "old", expectedPreviousHubNodeId: "old" }]);
    host.routes["replace-device/status"] = () => [503, { error: "not_ready" }];
    await ui.click("[data-replace-retire]");
    expect(ui.find("[data-retire-unchecked]")).not.toBeNull();
    expect(ui.find("[data-decommission-dialog]")).toBeNull();
  });

  it("says it is checking, and asks for a check again when that ran out", async () => {
    const { host } = await show(fleetOf("new", LOCAL, OLD), {
      "replace-device/status": () => [200, status("completed", { error: "Chat channels still connect through the replaced computer." })],
      "replace-device/arm": () => [200, status("enrolling_hub", { active: true })],
    });
    await ui.click("[data-replace-check]");
    expect(ui.text()).toContain("Checking whether the old computer can be disconnected.");
    expect(ui.find("[data-replace-step]")).toBeNull();
    expect(ui.find("[data-replace-cancel]"), "a cancel would drop the finished result").toBeNull();
    host.routes["replace-device/status"] = () => [200, status("failed", { error: "The request ran out." })];
    await tick(2000);
    expect(ui.find("[data-replace-retry]"), "that one moves the Hub").toBeNull();
    expect(ui.find("[data-replace-check]")).not.toBeNull();
  });

  it("asks nothing when the Hub moved on since the card was drawn", async () => {
    const warned = { error: "Chat channels still connect through the replaced computer." };
    const { host } = await show(fleetOf("new", LOCAL, OLD, THIRD), { "replace-device/status": () => [200, status("completed", warned)] });
    host.routes["replace-device/status"] = () => [200, status("completed", { ...warned, currentHubNodeId: "third" })];
    await ui.click("[data-replace-check]");
    expect(host.to("replace-device/arm")).toHaveLength(0);
    expect(ui.find("[data-replace-check]")).toBeNull();
  });

  it("offers no check once the Hub went back to the old computer", async () => {
    await show(fleetOf("old", LOCAL, OLD), {
      "replace-device/status": () => [200, status("completed", { currentHubNodeId: "old", error: "Chat channels still connect through the replaced computer." })],
    });
    expect(ui.find("[data-replace-note]")).not.toBeNull();
    expect(ui.find("[data-replace-check]")).toBeNull();
    expect(ui.find("[data-replace-retry]")).toBeNull();
  });

  it("says where the Hub went after a finished replacement", async () => {
    await show(fleetOf("third", LOCAL, OLD, THIRD), { "replace-device/status": () => [200, status("completed", { currentHubNodeId: "third" })] });
    const card = ui.find('[data-replace-progress="completed"]')?.textContent;
    expect(card).toContain("The Hub is on Studio now");
    expect(card).not.toContain("ready to use");
    expect(ui.find("[data-account-move-hub]")).not.toBeNull();
  });

  it("offers a retry after a failure and keeps a closed result closed", async () => {
    await show(fleetOf("old", LOCAL, OLD), { "replace-device/status": () => [200, status("failed", { error: "The Hub runs on a different computer." })] });
    expect(ui.find("[data-replace-note]")?.textContent).toContain("different computer");
    expect(ui.find("[data-replace-retry]")).not.toBeNull();
    await ui.click("[data-replace-dismiss]");
    expect(ui.find("[data-replace-progress]")).toBeNull();
  });
});

describe("notices", () => {
  it("names the computer that reset the fleet, without a way to close it", async () => {
    await show(fleetOf(null, LOCAL, OLD), {}, { fleetResetDisplaced: { displacedAtMs: NOW_MS, actorNodeName: "Studio" } });
    expect(ui.find("[data-fleet-reset-displaced]")?.textContent).toContain("Studio");
    expect(ui.find("[data-fleet-reset-displaced] button")).toBeNull();
  });

  it("lists blocked computers, unblocks one, and is silent on an older host", async () => {
    const entry = { id: "8D65 E213", fingerprint: FINGERPRINT, name: "Laptop", deniedUntilMs: NOW_MS + 840_000, strikes: 1 };
    const { host } = await show(fleetOf(null, LOCAL, OLD), { denied: () => [200, { denied: [entry] }], "denied/clear": () => [500, {}] });
    expect(ui.find("[data-blocked-join]")?.textContent).toContain("14 min left");
    await ui.click("[data-unblock-join]");
    expect(ui.find('[data-blocked-joins] [role="alert"]')).not.toBeNull();
    host.routes["denied/clear"] = () => [200, { cleared: true }];
    await ui.click("[data-unblock-join]");
    expect(ui.find("[data-blocked-joins]")).toBeNull();
    ui.unmount();
    await resetRecoveryStores();
    await show(fleetOf(null, LOCAL, OLD));
    expect(ui.find("[data-blocked-joins]")).toBeNull();
    expect(ui.find("[data-account-move-hub]")).toBeNull();
  });
});
