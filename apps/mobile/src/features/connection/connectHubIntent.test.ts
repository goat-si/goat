import { readFileSync } from "node:fs";
import { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { describe, expect, it, vi } from "vite-plus/test";
import {
  CONNECT_HUB_COPY,
  finishHubPairing,
  resolveConnectHubIntent,
  selectHubEnvironmentId,
} from "./connectHubIntent";

const oldHub = EnvironmentId.make("hub-a");
const newHub = EnvironmentId.make("hub-c");

describe("resolveConnectHubIntent", () => {
  it("keeps the desktop pairing path current across scan, recovery and empty states", () => {
    const path = "Settings › Machines › Devices that can connect › Pair a device";
    for (const file of [
      "./connectHubIntent.ts", "./connectionsNewRouteHelpers.ts", "./ConnectionsNewRouteScreen.tsx",
      "./pairingErrorCopy.ts", "../settings/DirectConnectionView.tsx", "../workspace/BotsTabScreen.tsx",
      "../../components/ui/onboardingErrorCopy.ts",
    ]) {
      const source = readFileSync(new URL(file, import.meta.url), "utf8");
      expect(source, file).toContain(path);
      expect(source.replaceAll(path, ""), file).not.toMatch(/Machines [→›] (Devices|Pair a device)/);
    }
  });

  it("directs each machine pairing flow to the desktop QR code", () => {
    const hint =
      "In GOAT Desktop, open Settings › Machines › Devices that can connect › Pair a device, then scan the QR code.";
    expect(CONNECT_HUB_COPY.hub).toEqual({ title: "Pair a machine", scanHint: hint });
    expect(CONNECT_HUB_COPY["add-server"]).toEqual({
      title: "Pair another machine",
      scanHint: hint,
    });
    expect(CONNECT_HUB_COPY["change-hub"]).toEqual({
      title: "Change machine",
      scanHint: `${hint} Your current machine is removed from this phone after the new one connects.`,
    });
  });

  it("connects the first hub on a phone without saved local environments", () => {
    expect(resolveConnectHubIntent({ savedEnvironmentCount: 0 })).toBe("hub");
  });

  it("changes the hub by default even when Advanced servers are saved", () => {
    expect(resolveConnectHubIntent({ savedEnvironmentCount: 2 })).toBe("change-hub");
  });

  it.each(["hub", "change-hub", "add-server"])("keeps explicit %s intent", (intent) => {
    expect(resolveConnectHubIntent({ intent, savedEnvironmentCount: 2 })).toBe(intent);
  });

  it("lets add-route win over an explicit change-hub intent", () => {
    expect(
      resolveConnectHubIntent({ routeFor: oldHub, intent: "change-hub", savedEnvironmentCount: 2 }),
    ).toBe("add-route");
    expect(CONNECT_HUB_COPY["add-route"].title).toBe("Add route");
  });

  it.each([0, 2])("ignores unknown intents with %s saved environments", (savedEnvironmentCount) => {
    expect(resolveConnectHubIntent({ intent: "unknown", savedEnvironmentCount })).toBe(
      savedEnvironmentCount === 0 ? "hub" : "change-hub",
    );
  });

  it("selects the first local environment when migrating without a stored hub", () => {
    expect(selectHubEnvironmentId([{ environmentId: oldHub }, { environmentId: newHub }])).toBe(
      oldHub,
    );
    expect(selectHubEnvironmentId([])).toBeNull();
  });
});

describe("finishHubPairing", () => {
  it("preserves a re-paired hub with the same id", async () => {
    const removeEnvironment = vi.fn(async () => AsyncResult.success(undefined));
    await expect(
      finishHubPairing({
        pairedEnvironmentId: oldHub,
        intent: "change-hub",
        replaceEnvironmentId: oldHub,
        removeEnvironment,
      }),
    ).resolves.toEqual({ removed: false, removalFailed: false });
    expect(removeEnvironment).not.toHaveBeenCalled();
  });

  it("removes only the old hub after pairing a different id", async () => {
    const removeEnvironment = vi.fn(async () => AsyncResult.success(undefined));
    await expect(
      finishHubPairing({
        pairedEnvironmentId: newHub,
        intent: "change-hub",
        replaceEnvironmentId: oldHub,
        removeEnvironment,
      }),
    ).resolves.toEqual({ removed: true, removalFailed: false });
    expect(removeEnvironment.mock.calls).toEqual([[oldHub]]);
  });

  // P0-02.2 (GOAT 1 #3633): Change hub removed the old hub, and every computer reached only through it, without asking.
  it("keeps the old hub when the person declines removing it", async () => {
    const removeEnvironment = vi.fn(async () => AsyncResult.success(undefined));
    const confirmRemoval = vi.fn(async () => false);
    await expect(
      finishHubPairing({
        pairedEnvironmentId: newHub,
        intent: "change-hub",
        replaceEnvironmentId: oldHub,
        removeEnvironment,
        confirmRemoval,
      }),
    ).resolves.toEqual({ removed: false, removalFailed: false });
    expect(confirmRemoval.mock.calls).toEqual([[oldHub]]);
    expect(removeEnvironment).not.toHaveBeenCalled();
  });

  it("removes the old hub once the person confirms", async () => {
    const removeEnvironment = vi.fn(async () => AsyncResult.success(undefined));
    await expect(
      finishHubPairing({
        pairedEnvironmentId: newHub,
        intent: "change-hub",
        replaceEnvironmentId: oldHub,
        removeEnvironment,
        confirmRemoval: async () => true,
      }),
    ).resolves.toEqual({ removed: true, removalFailed: false });
    expect(removeEnvironment.mock.calls).toEqual([[oldHub]]);
  });

  it("does not remove the old hub when the pairing attempt ended while the question was open", async () => {
    const removeEnvironment = vi.fn(async () => AsyncResult.success(undefined));
    let current = true;
    await expect(
      finishHubPairing({
        pairedEnvironmentId: newHub,
        intent: "change-hub",
        replaceEnvironmentId: oldHub,
        removeEnvironment,
        confirmRemoval: async () => {
          // The screen left (route replaced or unmounted) before the person answered.
          current = false;
          return true;
        },
        isCurrent: () => current,
      }),
    ).resolves.toEqual({ removed: false, removalFailed: false });
    expect(removeEnvironment).not.toHaveBeenCalled();
  });

  it("waits for removal to finish", async () => {
    let finishRemoval = (_result: AsyncResult.AsyncResult<unknown, unknown>) => {};
    const pending = new Promise<AsyncResult.AsyncResult<unknown, unknown>>((resolve) => {
      finishRemoval = resolve;
    });
    let finished = false;
    const completion = finishHubPairing({
      pairedEnvironmentId: newHub,
      intent: "change-hub",
      replaceEnvironmentId: oldHub,
      removeEnvironment: () => pending,
    }).then((result) => {
      finished = true;
      return result;
    });
    expect(finished).toBe(false);
    finishRemoval(AsyncResult.success(undefined));
    await expect(completion).resolves.toEqual({ removed: true, removalFailed: false });
  });

  it("reports failed removal so the caller keeps the screen open", async () => {
    const removeEnvironment = vi.fn(async () =>
      AsyncResult.failure(Cause.fail(new Error("Offline"))),
    );
    await expect(
      finishHubPairing({
        pairedEnvironmentId: newHub,
        intent: "change-hub",
        replaceEnvironmentId: oldHub,
        removeEnvironment,
      }),
    ).resolves.toEqual({ removed: false, removalFailed: true });
  });

  it("reports a rejected removal", async () => {
    await expect(
      finishHubPairing({
        pairedEnvironmentId: newHub,
        intent: "change-hub",
        replaceEnvironmentId: oldHub,
        removeEnvironment: () => Promise.reject(new Error("Offline")),
      }),
    ).resolves.toEqual({ removed: false, removalFailed: true });
  });

  it.each(["hub", "add-server", "add-route"] as const)("never removes for %s", async (intent) => {
    const removeEnvironment = vi.fn(async () => AsyncResult.success(undefined));
    await expect(
      finishHubPairing({
        pairedEnvironmentId: newHub,
        intent,
        replaceEnvironmentId: oldHub,
        removeEnvironment,
      }),
    ).resolves.toEqual({ removed: false, removalFailed: false });
    expect(removeEnvironment).not.toHaveBeenCalled();
  });

  it("does not remove when there is no previous hub", async () => {
    const removeEnvironment = vi.fn(async () => AsyncResult.success(undefined));
    await expect(
      finishHubPairing({
        pairedEnvironmentId: newHub,
        intent: "change-hub",
        replaceEnvironmentId: null,
        removeEnvironment,
      }),
    ).resolves.toEqual({ removed: false, removalFailed: false });
    expect(removeEnvironment).not.toHaveBeenCalled();
  });
});
