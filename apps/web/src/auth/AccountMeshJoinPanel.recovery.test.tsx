// @vitest-environment jsdom
// A join that no other computer approves always has a way on (issue #7089).
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { accountHost, hostClient, INVITE, liveAccount, meshJoin, mount, NOW_MS, resetRecoveryStores, signedInAccount, tick, waitingAccount, type AccountHost } from "../test/accountRecoveryKit.tsx";
import { AccountMeshJoinPanel } from "./AccountMeshJoinPanel.tsx";
import type { CloudAccountMeshJoinInfo } from "./cloudAccountCodec.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
let ui: ReturnType<typeof mount>;
const status = (phase: string | null, error: string | null = null) => ({
  active: phase === "armed", phase, targetNodeId: "new", currentHubNodeId: null, replacingNodeId: null, canRetirePrevious: false, error,
});

beforeEach(() => {
  vi.useFakeTimers({ now: NOW_MS });
  setWebLocaleForTest("en");
});
afterEach(async () => {
  try {
    ui?.unmount();
    await resetRecoveryStores();
  } finally {
    setWebLocaleForTest(null);
    vi.restoreAllMocks();
    vi.useRealTimers();
  }
});

// Let the subscribed clock observe the deadline without replaying every intervening second.
async function tickTo(timeMs: number) {
  vi.setSystemTime(timeMs - 1000);
  await tick(1000);
}

async function show(join: CloudAccountMeshJoinInfo, routes: AccountHost["routes"] = {}) {
  const host = accountHost(routes);
  liveAccount(host, waitingAccount(join));
  const { client, fake } = hostClient();
  const joinInvite = vi.spyOn(client, "machineJoinInvite").mockResolvedValue({ ok: true, value: { machines: 2 } });
  const onCancel = vi.fn();
  // nowMs as the account store passes it here: it does not move while no sign-in is pending.
  ui = mount(<AccountMeshJoinPanel meshJoin={join} nowMs={NOW_MS} onRetryStatus={() => {}} onRetrySignIn={() => {}} onCancel={onCancel} />, client, fake);
  await tick();
  return { host, joinInvite, onCancel };
}

describe("AccountMeshJoinPanel without another computer", () => {
  it("offers support with the fleet id on a host that cannot reset", async () => {
    await show(meshJoin({ listedHostCount: 2 }));
    expect(ui.find("[data-mesh-join-listed-hosts]")?.textContent).toContain("2");
    expect(ui.find("[data-mesh-join-fleet-reset]")).toBeNull();
    expect(ui.find("[data-mesh-join-fleet-id]")?.textContent).toBe("mesh_demo_home_001");
    expect(ui.find("[data-mesh-join-support-reset]")?.textContent).toBe("Request fleet reset from support");
  });

  it("offers the reset as a secondary action where the service has it", async () => {
    await show(meshJoin({ fleetResetSupported: true }));
    const reset = ui.find("[data-mesh-join-fleet-reset]");
    expect(reset?.className).toBe("goat2-onb-btn-secondary");
    expect(ui.find("[data-mesh-join-support-reset]")).toBeNull();
  });

  it("counts a denial down although nowMs stands still, and leaves no timer behind", async () => {
    const deniedUntilMs = NOW_MS + 898_000;
    await show(meshJoin({ state: "refused", refusalCode: "denied_by_member", deniedUntilMs, canRetry: true }));
    const timer = () => ui.find("[data-mesh-join-denied-timer]")?.textContent;
    expect(timer()).toBe("You can ask again in 14m 58s");
    await tick(2000);
    expect(timer()).toBe("You can ask again in 14m 56s");
    expect(ui.find<HTMLButtonElement>("[data-mesh-join-retry-signin]")?.disabled, "a member may lift it early").toBe(false);
    act(() => setWebLocaleForTest("ko"));
    expect(timer()).toBe("14분 56초 뒤에 다시 요청할 수 있어요");
    act(() => setWebLocaleForTest("en"));
    await tickTo(deniedUntilMs);
    expect(timer()).toBe("You can ask again now.");
    ui.unmount();
    expect(vi.getTimerCount()).toBe(0);
  });

  it("says why the wait is long and how the other computer ends it, until it is over", async () => {
    const deniedUntilMs = NOW_MS + 86_400_000;
    await show(meshJoin({ state: "refused", refusalCode: "denied_by_member", deniedUntilMs, canRetry: true }));
    const help = () => ui.find("[data-mesh-join-denied-help]")?.textContent;
    expect(help()).toContain("15 minutes, then 2 hours, then 24 hours");
    expect(help()).toContain('find "Blocked computers" and choose "Unblock"');
    expect(ui.find("[data-mesh-join-invite-input]"), "a code gets past the wait").not.toBeNull();
    await tickTo(deniedUntilMs + 1000);
    expect(help()).toBeUndefined();
    ui.unmount();
    await show(meshJoin({ state: "refused", refusalCode: "denied_by_member", canRetry: true }));
    expect(help(), "no time came with the denial").toContain("up to 24 hours");
    expect(ui.find("[data-mesh-join-denied-timer]")).toBeNull();
  });

  it("does not let a person wait for a phone that cannot approve alone", async () => {
    await show(meshJoin({ listedHostCount: 1 }));
    expect(ui.find("[data-mesh-join-phone-note]")?.textContent).toContain("only while your other computer is on");
    ui.unmount();
    await show(meshJoin({ listedHostCount: 0 }));
    expect(ui.find("[data-mesh-join-phone-note]")).toBeNull();
  });

  it("explains each refusal and offers nothing for an account being deleted", async () => {
    await show(meshJoin({ state: "refused", refusalCode: "account_deleting", reason: "raw text" }));
    expect(ui.text()).toContain("being deleted");
    expect(ui.find("[data-mesh-join-ladder]")).toBeNull();
    ui.unmount();
    await show(meshJoin({ state: "refused", refusalCode: "other", reason: "raw text" }));
    expect(ui.text()).toContain("raw text");
    expect(ui.find("[data-mesh-join-ladder]")).not.toBeNull();
  });

  it("joins with an invite taken from a pasted command and reads the account again", async () => {
    const { host, joinInvite } = await show(meshJoin());
    await ui.type("[data-mesh-join-invite-input]", "192.168.0.2");
    await ui.click("[data-mesh-join-invite-submit]");
    expect(ui.find("[data-mesh-join-invite-error]")).not.toBeNull();
    expect(joinInvite).not.toHaveBeenCalled();
    await ui.type("[data-mesh-join-invite-input]", "goat2-pen join " + INVITE);
    const before = host.to("status").length;
    await ui.click("[data-mesh-join-invite-submit]");
    expect(joinInvite).toHaveBeenCalledExactlyOnceWith({ token: INVITE });
    expect(host.to("status").length).toBeGreaterThan(before);
    expect(ui.find("[data-mesh-join-invite-joined]")).not.toBeNull();
  });

  it("does not take the Enter that ends a composition as a submit", async () => {
    const { joinInvite } = await show(meshJoin());
    await ui.type("[data-mesh-join-invite-input]", INVITE);
    const enter = new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, isComposing: true });
    act(() => void ui.find("[data-mesh-join-invite-input]")?.dispatchEvent(enter));
    expect(enter.defaultPrevented).toBe(true);
    expect(joinInvite).not.toHaveBeenCalled();
  });

  it("warns that this computer's bots give way", async () => {
    await show(meshJoin());
    await tick(50);
    expect(ui.find("[data-mesh-join-bots-warning]")?.textContent).toContain("Projects and files stay");
  });

  it("arms on tick, withdraws on untick, and hides the choice on an older host", async () => {
    const { host } = await show(meshJoin(), {
      "replace-device/status": () => [200, status(null)],
      "replace-device/arm": () => [200, status("armed")],
      "replace-device/cancel": () => [200, status("cancelled")],
    });
    const box = () => ui.find<HTMLInputElement>("[data-mesh-join-make-hub]");
    await ui.click("[data-mesh-join-make-hub]");
    expect(host.to("replace-device/arm")).toEqual([{ preferMakeHub: true }]);
    expect(box()?.checked).toBe(true);
    await ui.click("[data-mesh-join-make-hub]");
    expect(host.to("replace-device/cancel")).toHaveLength(1);
    expect(box()?.checked).toBe(false);
    ui.unmount();
    await resetRecoveryStores();
    await show(meshJoin());
    expect(box()).toBeNull();
    expect(ui.find("[data-mesh-join-invite-input]")).not.toBeNull();
  });

  it("unticks a choice the host let run out, and says why", async () => {
    const answers = [status("armed"), status("failed", "The device replacement took too long. Start it again.")];
    await show(meshJoin(), { "replace-device/status": () => [200, answers.length > 1 ? answers.shift() : answers[0]] });
    expect(ui.find<HTMLInputElement>("[data-mesh-join-make-hub]")?.checked).toBe(true);
    await tick(2000);
    expect(ui.find<HTMLInputElement>("[data-mesh-join-make-hub]")?.checked).toBe(false);
    expect(ui.text()).toContain("took too long");
  });

  it("shows the steps once the move began; until then the ticked box says it all", async () => {
    const answers = [status("armed"), status("enrolling_hub")];
    await show(meshJoin(), { "replace-device/status": () => [200, answers.length > 1 ? answers.shift() : answers[0]] });
    expect(ui.find("[data-replace-progress]")).toBeNull();
    await tick(2000);
    expect(ui.find('[data-replace-step="enrolling_hub"]')?.getAttribute("data-state")).toBe("current");
  });

  it("withdraws the armed choice before leaving the join", async () => {
    let answer: (() => void) | undefined;
    const { onCancel } = await show(meshJoin(), {
      "replace-device/status": () => [200, status("armed")],
      "replace-device/cancel": () => new Promise((resolve) => { answer = () => resolve([200, status("cancelled")]); }),
    });
    await ui.click("[data-mesh-join-cancel]");
    expect(onCancel).not.toHaveBeenCalled();
    answer?.();
    await tick();
    expect(onCancel).toHaveBeenCalledOnce();
  });

  it("stays and says so when the choice cannot be withdrawn", async () => {
    const { onCancel } = await show(meshJoin({ state: "joining" }), {
      "replace-device/status": () => [200, status("armed")],
      "replace-device/cancel": () => [500, { error: "not_saved" }],
    });
    await ui.click("[data-mesh-join-cancel]");
    expect(onCancel).not.toHaveBeenCalled();
    expect(ui.find("[data-mesh-join-hub-error]")).not.toBeNull();
  });

  it("does not point to another computer when the account has none", async () => {
    await show(meshJoin({ listedHostCount: 0, targetMeshId: null }));
    expect(ui.text()).toContain("lists no other computer");
    expect(ui.text()).not.toContain("Open GOAT on your other computer");
    expect(ui.text()).not.toContain("include this fleet ID");
  });

  it("keeps the other ways one step away while an approval is pending, the Hub choice in view", async () => {
    await show(meshJoin({ state: "pending_approval", requestId: "8D65 E213" }), { "replace-device/status": () => [200, status(null)] });
    expect(ui.container.querySelectorAll("[data-mesh-join-make-hub]")).toHaveLength(1);
    expect(ui.find("[data-mesh-join-ladder]")).toBeNull();
    await ui.click("[data-mesh-join-other-ways]");
    expect(ui.find("[data-mesh-join-ladder]")).not.toBeNull();
    expect(ui.container.querySelectorAll("[data-mesh-join-make-hub]")).toHaveLength(1);
  });

  it("gives every clearable conflict a way to try again, and the reset where it exists", async () => {
    await show(meshJoin({ state: "conflict_non_solo", blocker: "paired_devices" }));
    expect(ui.find("[data-mesh-join-retry-signin]")).not.toBeNull();
    ui.unmount();
    await show(meshJoin({ state: "conflict_non_solo", blocker: "prior_mesh_history" }));
    expect(ui.find("[data-mesh-join-support-reset]")).not.toBeNull();
    ui.unmount();
    await show(meshJoin({ state: "conflict_non_solo", blocker: "multi_member_mesh", fleetResetSupported: true }));
    expect(ui.find("[data-mesh-join-fleet-reset]")).not.toBeNull();
    expect(ui.find("[data-mesh-join-request-reset]")).toBeNull();
    ui.unmount();
    await show(meshJoin({ state: "conflict_non_solo", blocker: "multi_member_mesh_bound", fleetResetSupported: true }));
    expect(ui.find("[data-mesh-join-fleet-reset]")).toBeNull();
  });

  it("does not poll a finished account for a replacement", async () => {
    const host = accountHost({ "replace-device/status": () => [200, status(null)] });
    liveAccount(host, signedInAccount());
    ui = mount(<AccountMeshJoinPanel meshJoin={meshJoin()} onRetryStatus={() => {}} onRetrySignIn={() => {}} onCancel={() => {}} />);
    await tick(20_000);
    expect(host.to("replace-device/status")).toHaveLength(1);
  });
});
