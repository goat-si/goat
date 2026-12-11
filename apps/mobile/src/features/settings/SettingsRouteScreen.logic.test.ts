import { EnvironmentId } from "@goat2/contracts";
import { describe, expect, it } from "vite-plus/test";

import {
  GOAT2_PEN_CONNECTION_TAG,
  isGoat2PenTarget,
  resolveAutoSettleReferenceEnvironmentId,
  resolveSettingsSurfaceVisibility,
} from "./SettingsRouteScreen.logic";

describe("resolveAutoSettleReferenceEnvironmentId", () => {
  const firstId = EnvironmentId.make("first");
  const secondId = EnvironmentId.make("second");

  it("waits for an earlier grant before exposing a later writable reference", () => {
    const second = { environmentId: secondId, canWriteSettings: true };
    expect(
      resolveAutoSettleReferenceEnvironmentId([
        { environmentId: firstId, canWriteSettings: null },
        second,
      ]),
    ).toBeNull();
    expect(
      resolveAutoSettleReferenceEnvironmentId([
        { environmentId: firstId, canWriteSettings: false },
        second,
      ]),
    ).toBe(secondId);
    expect(
      resolveAutoSettleReferenceEnvironmentId([
        { environmentId: firstId, canWriteSettings: true },
        second,
      ]),
    ).toBe(firstId);
  });

  it("waits before showing a read-only fallback until all grants are resolved", () => {
    expect(
      resolveAutoSettleReferenceEnvironmentId([
        { environmentId: firstId, canWriteSettings: false },
        { environmentId: secondId, canWriteSettings: null },
      ]),
    ).toBeNull();
    expect(
      resolveAutoSettleReferenceEnvironmentId([
        { environmentId: firstId, canWriteSettings: false },
        { environmentId: secondId, canWriteSettings: false },
      ]),
    ).toBe(firstId);
  });
});

describe("resolveSettingsSurfaceVisibility", () => {
  const goat2Target = { entry: { target: { _tag: GOAT2_PEN_CONNECTION_TAG } } };
  const v1Target = { entry: { target: { _tag: "PrimaryConnectionTarget" } } };

  it("identifies GOAT 2 Pen targets accurately", () => {
    expect(isGoat2PenTarget(goat2Target)).toBe(true);
    expect(isGoat2PenTarget(v1Target)).toBe(false);
  });

  it("keeps Notifications visible in pure Pen mode while hiding Clerk account and legacy/server rows", () => {
    const visibility = resolveSettingsSurfaceVisibility({
      hasCloudConfig: false,
      isGoatConnectEnabled: false,
      environments: [],
      selectedTargets: [],
    });
    expect(visibility).toEqual({
      isGoat2HostMode: true,
      isPenMode: true,
      showAccountRow: false,
      showGoat2AccountRow: true,
      showNotificationsRow: true,
      showHubDevicesRow: false,
      showGoatConnectComingSoonRow: false,
      showServerSettingsSection: false,
      showScheduledTasksRow: false,
    });
  });

  it("hides dead Clerk Account UI, Server settings / Provider accounts, and legacy v1 rows on GOAT 2 hosts even when cloud config exists", () => {
    const connected = resolveSettingsSurfaceVisibility({
      hasCloudConfig: true,
      isGoatConnectEnabled: true,
      environments: [goat2Target],
      selectedTargets: [goat2Target],
    });
    expect(connected).toEqual({
      isGoat2HostMode: true,
      isPenMode: true,
      showAccountRow: false,
      showGoat2AccountRow: true,
      showNotificationsRow: true,
      showHubDevicesRow: false,
      showGoatConnectComingSoonRow: false,
      showServerSettingsSection: false,
      showScheduledTasksRow: false,
    });

    const offline = resolveSettingsSurfaceVisibility({
      hasCloudConfig: true,
      isGoatConnectEnabled: true,
      environments: [goat2Target],
      selectedTargets: [],
    });
    expect(offline.isGoat2HostMode).toBe(true);
    expect(offline.showAccountRow).toBe(false);
    expect(offline.showNotificationsRow).toBe(true);
    expect(offline.showServerSettingsSection).toBe(false);
    expect(offline.showHubDevicesRow).toBe(false);
    expect(offline.showScheduledTasksRow).toBe(false);
  });

  it("preserves legacy v1 rows when a v1 host is selected, and hides them when filtering to a GOAT 2 host in mixed mode", () => {
    const mixedAll = resolveSettingsSurfaceVisibility({
      hasCloudConfig: true,
      isGoatConnectEnabled: true,
      environments: [v1Target, goat2Target],
      selectedTargets: [v1Target, goat2Target],
    });
    expect(mixedAll.isGoat2HostMode).toBe(false);
    expect(mixedAll.isPenMode).toBe(true);
    expect(mixedAll.showNotificationsRow).toBe(true);
    expect(mixedAll.showServerSettingsSection).toBe(true);
    expect(mixedAll.showAccountRow).toBe(true);

    const mixedFilteredToGoat2 = resolveSettingsSurfaceVisibility({
      hasCloudConfig: true,
      isGoatConnectEnabled: true,
      environments: [v1Target, goat2Target],
      selectedTargets: [goat2Target],
    });
    expect(mixedFilteredToGoat2.isGoat2HostMode).toBe(true);
    expect(mixedFilteredToGoat2.showNotificationsRow).toBe(true);
    expect(mixedFilteredToGoat2.showAccountRow).toBe(false);
    expect(mixedFilteredToGoat2.showServerSettingsSection).toBe(false);
    expect(mixedFilteredToGoat2.showHubDevicesRow).toBe(false);
    expect(mixedFilteredToGoat2.showScheduledTasksRow).toBe(false);
  });

  it("preserves Notifications and v1 rows in local v1 mode without cloud config", () => {
    const localV1 = resolveSettingsSurfaceVisibility({
      hasCloudConfig: false,
      isGoatConnectEnabled: false,
      environments: [v1Target],
      selectedTargets: [v1Target],
    });
    expect(localV1).toEqual({
      isGoat2HostMode: false,
      isPenMode: true,
      showAccountRow: false,
      showGoat2AccountRow: false,
      showNotificationsRow: true,
      showHubDevicesRow: true,
      showGoatConnectComingSoonRow: true,
      showServerSettingsSection: true,
      showScheduledTasksRow: true,
    });
  });
});
