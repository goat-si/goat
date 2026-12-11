// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it } from "vitest";
import { DeviceHostId, EnvironmentId, type DeviceServiceState } from "@goat2/contracts";
import { AppAtomRegistryProvider } from "../../rpc/atomRegistry";
import { V1Boundary } from "../../seam/goat2/surfaces";
import { Dialog } from "../ui/dialog";
import { WizardPopup } from "../ui/wizard";
import { AgentDeviceSetupStatus, DeviceSetup } from "./DeviceSetup";

describe("DeviceSetup", () => {
  it("shows the failed host detail", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const hostId = DeviceHostId.make("local");
    const state: DeviceServiceState = {
      hosts: [{ id: hostId, kind: "local", label: "Local", platforms: [], hubInstalled: true, agentDeviceInstalled: false }],
      hostStatus: "failed", hostStatusDetail: "Host could not start", hostStatuses: { [hostId]: { status: "failed" } },
      devices: [], sessions: [], onboardingCompleted: false, agentAccessEnabled: false, hubBasePath: "/api/device-hub", revision: 1,
    };
    const container = document.createElement("div"); document.body.append(container);
    const root = createRoot(container);
    await act(async () => { root.render(createElement(V1Boundary, null, createElement(AppAtomRegistryProvider, null, createElement(Dialog, { open: true }, createElement(WizardPopup, null, createElement(DeviceSetup, { environmentId: EnvironmentId.make("goat2-local"), state })))))); });
    expect([...document.body.querySelectorAll('[role="alert"]')].some((item) => item.textContent?.includes("Host could not start"))).toBe(true);
    await act(async () => root.unmount());
    container.remove();
  });

  it("shows Ready for agent access even when agentDeviceInstalled is false", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const hostId = DeviceHostId.make("local");
    const state: DeviceServiceState = {
      hosts: [{ id: hostId, kind: "local", label: "Local", platforms: [], hubInstalled: true, agentDeviceInstalled: false }],
      hostStatus: "ready", hostStatuses: { [hostId]: { status: "ready" } },
      devices: [], sessions: [], onboardingCompleted: true, agentAccessEnabled: true, hubBasePath: "/api/device-hub", revision: 1,
    };
    const container = document.createElement("div"); document.body.append(container);
    const root = createRoot(container);
    await act(async () => { root.render(createElement(V1Boundary, null, createElement(AgentDeviceSetupStatus, { state, pending: false }))); });
    expect(container.textContent).toContain("Ready");
    await act(async () => root.unmount());
    container.remove();
  });
});
