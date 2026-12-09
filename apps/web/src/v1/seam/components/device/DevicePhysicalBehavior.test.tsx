// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { Cause } from "effect";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DeviceControlsRail } from "../../../components/device/DeviceControlsRail";
import { DeviceWorkspace } from "../../../components/device/DeviceWorkspace";
import { DeviceToolsPanel } from "../../../components/device/DeviceToolsPanel";
import { DeviceOwnership } from "../../../components/device/DeviceOwnership";
import { ToastProvider } from "../../../components/ui/toast";
import { loadWebLocale, setWebLocaleForTest } from "../../../../i18n";
import type { ComponentProps } from "react";

const state = vi.hoisted(() => ({ calls: [] as Array<{ action: string; input: unknown }>, failWith: null as string | null }));
vi.mock("~/state/device", () => ({
  deviceEnvironment: { physicalPause: "pause", physicalResume: "resume", physicalControlMode: "control", adbDisconnect: "disconnect", androidResume: "androidResume", androidControlMode: "androidControl" },
  readDevicePhysicalMeta: (d: { transport: string; paused?: boolean; allowControl?: boolean; platform: string; id: string }) => ({ transport: d.transport, paused: d.paused ?? false, allowControl: d.allowControl ?? null, wirelessAdb: d.platform === "android" && d.id.includes(":") }),
  useDeviceHubAccess: () => null, refreshDeviceHubAccess: vi.fn(),
}));
vi.mock("~/state/use-atom-command", () => ({ useAtomCommand: (action: string) => async ({ input }: { input: unknown }) => { state.calls.push({ action, input }); return state.failWith === null ? { _tag: "Success" } : { _tag: "Failure", cause: Cause.fail(new Error(state.failWith)) }; } }));
vi.mock("~/state/session", () => ({ useEnvironmentScope: () => true }));
vi.mock("~/state/entities", () => ({ useQuietThreadShell: () => ({ title: null, archivedAt: null }) }));
vi.mock("@tanstack/react-router", () => ({ Link: ({ children }: { children: React.ReactNode }) => <a>{children}</a> }));
vi.mock("../../../components/device/useDeviceControls", () => ({ useDeviceControls: () => controls }));
vi.mock("../../../components/device/useDocumentVisible", () => ({ useDocumentVisible: () => true }));
vi.mock("../../../components/device/DeviceStreamView", () => ({ DeviceStreamView: () => <div /> }));
vi.mock("../../../components/device/deviceHubAtoms", () => ({ deviceEventLogAtom: () => null }));

const controls = { detail: null, pending: false, error: null, foregroundApp: null, disabled: false, act: vi.fn() } as unknown as ComponentProps<typeof DeviceControlsRail>["controls"];
const view = { phone: false, streaming: true, phoneUnavailableReason: null, showPhone: vi.fn(), showFlat: vi.fn(), resetView: vi.fn(), keyboard: null } as unknown as ComponentProps<typeof DeviceControlsRail>["view"];
const device = (platform: "ios" | "android", physical = true) => ({ id: platform === "ios" ? "iphone" : "10.0.0.1:5555", hostId: "local", name: "phone", version: "1", platform, physical, booted: true, transport: "wifi", allowControl: false }) as unknown as ComponentProps<typeof DeviceWorkspace>["device"];
const environmentId = "env" as ComponentProps<typeof DeviceWorkspace>["environmentId"];
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => { (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true; state.calls = []; state.failWith = null; host = document.createElement("div"); document.body.append(host); root = createRoot(host); });
afterEach(async () => { await act(async () => root.unmount()); host.remove(); document.body.innerHTML = ""; setWebLocaleForTest(null); });
const button = (label: string) => [...host.querySelectorAll("button")].find((el) => el.getAttribute("aria-label") === label || el.textContent?.trim() === label);

describe("physical device controls", () => {
  const renderWorkspace = (value: ReturnType<typeof device>) => root.render(<ToastProvider><DeviceWorkspace environmentId={environmentId} device={value} hostLabel="host" hostKind="local" hostDiagnostics={undefined} visible onClose={vi.fn()} onPowerOff={vi.fn()} /></ToastProvider>);
  const pausedAndroid = () => ({ ...device("android"), id: "R5CT1234", transport: "usb", paused: true }) as unknown as ReturnType<typeof device>;
  it("offers Resume only for a paused physical Android phone and resumes it", async () => {
    await act(async () => renderWorkspace(device("android")));
    expect(button("Resume")).toBeUndefined();
    await act(async () => renderWorkspace(pausedAndroid()));
    expect(host.querySelector("[data-physical-control-bar]")?.textContent).toContain("Paused");
    await act(async () => button("Resume")!.click());
    expect(state.calls).toEqual([{ action: "androidResume", input: { serial: "R5CT1234", hostId: "local" } }]);
  });
  it("tells the person when resuming an Android phone failed", async () => {
    state.failWith = "Phone is offline";
    await act(async () => renderWorkspace(pausedAndroid()));
    await act(async () => button("Resume")!.click());
    await vi.waitFor(() => expect(document.body.textContent).toContain("Couldn't resume phone"));
    expect(document.body.textContent).toContain("Phone is offline");
    expect(button("Resume")).toBeDefined();
  });
  it("enables iOS control and disconnects wireless Android", async () => {
    const render = (value: ReturnType<typeof device>) => root.render(<DeviceWorkspace environmentId={environmentId} device={value} hostLabel="host" hostKind="local" hostDiagnostics={undefined} visible onClose={vi.fn()} onPowerOff={vi.fn()} />);
    await act(async () => render(device("ios")));
    await act(async () => button("Enable control")!.click());
    expect(state.calls).toContainEqual({ action: "control", input: { udid: "iphone", allowControl: true } });
    await act(async () => render(device("android")));
    expect(host.querySelector("[data-physical-control-bar]")?.textContent).toContain("Wi-Fi");
    await act(async () => button("Disconnect")!.click());
    expect(state.calls).toContainEqual({ action: "disconnect", input: { address: "10.0.0.1:5555" } });
  });
  const usbAndroid = (allowControl: boolean | undefined) => ({ ...device("android"), id: "R5CT1234", transport: "usb", allowControl }) as unknown as ReturnType<typeof device>;
  it("enables control on a read-only physical Android phone", async () => {
    await act(async () => renderWorkspace(usbAndroid(false)));
    const bar = host.querySelector("[data-physical-control-bar]");
    expect(bar?.textContent).toContain("Read-only");
    expect(bar?.textContent).toContain("USB");
    expect(button("Disable control")).toBeUndefined();
    await act(async () => button("Enable control")!.click());
    expect(state.calls).toEqual([{ action: "androidControl", input: { serial: "R5CT1234", allowControl: true, hostId: "local" } }]);
  });
  it("disables control on a physical Android phone the operator allowed", async () => {
    await act(async () => renderWorkspace(usbAndroid(true)));
    expect(host.querySelector("[data-physical-control-bar]")?.textContent).toContain("Control allowed");
    expect(button("Enable control")).toBeUndefined();
    await act(async () => button("Disable control")!.click());
    expect(state.calls).toEqual([{ action: "androidControl", input: { serial: "R5CT1234", allowControl: false, hostId: "local" } }]);
  });
  it("shows why changing Android control failed", async () => {
    state.failWith = "Device support is off";
    await act(async () => renderWorkspace(usbAndroid(false)));
    await act(async () => button("Enable control")!.click());
    await vi.waitFor(() => expect(host.querySelector('[role="alert"]')?.textContent).toContain("Device support is off"));
    expect(button("Enable control")?.disabled).toBe(false);
  });
  it("offers no Android control toggle when the host does not report control", async () => {
    await act(async () => renderWorkspace(usbAndroid(undefined)));
    expect(host.querySelector("[data-physical-control-bar]")).not.toBeNull();
    expect(button("Enable control")).toBeUndefined();
    expect(button("Disable control")).toBeUndefined();
  });
  it("keeps the iOS bar on the iOS control route", async () => {
    await act(async () => renderWorkspace({ ...device("ios"), allowControl: true } as unknown as ReturnType<typeof device>));
    expect(button("Disable control")).toBeUndefined();
    expect(button("Take over manually")).toBeDefined();
    await act(async () => renderWorkspace(device("ios")));
    await act(async () => button("Enable control")!.click());
    expect(state.calls).toEqual([{ action: "control", input: { udid: "iphone", allowControl: true } }]);
  });
  it("routes lock and volume to iOS, lock only to Android", async () => {
    const pressButton = vi.fn();
    const render = (platform: "ios" | "android", physical: boolean) => root.render(<DeviceControlsRail platform={platform} physical={physical} hostKind="local" handle={{ pressButton, rotate: vi.fn(), inputConnected: true }} view={view} controls={controls} screenshotPending={false} onScreenshot={vi.fn()} toolsOpen={false} onTools={vi.fn()} onClose={vi.fn()} onPowerOff={vi.fn()} />);
    await act(async () => render("ios", true));
    for (const label of ["Lock / Wake", "Volume up", "Volume down"]) await act(async () => button(label)!.click());
    expect(pressButton.mock.calls.map((call) => call[0])).toEqual(["power", "volumeUp", "volumeDown"]);
    await act(async () => render("android", true));
    expect(button("Lock / Wake")).toBeDefined();
    expect(button("Volume up")).toBeUndefined();
    expect(button("Volume down")).toBeUndefined();
    await act(async () => button("Lock / Wake")!.click());
    expect(pressButton).toHaveBeenLastCalledWith("power");
    await act(async () => button("More device actions")!.click());
    expect(document.body.textContent).toContain("Close device panel");
    expect(document.body.textContent).not.toContain("Power off device");
    await act(async () => button("More device actions")!.click());
    await act(async () => render("ios", false));
    expect(button("Lock / Wake")).toBeUndefined();
    await act(async () => button("More device actions")!.click());
    expect(document.body.textContent).toContain("Power off device");
  });
  it("hides simulator tools on physical devices and translates tools and ownership", async () => {
    await loadWebLocale("ko"); setWebLocaleForTest("ko");
    const renderTools = (physical: boolean) => root.render(<DeviceToolsPanel controls={controls} device={device("ios", physical)} hostDiagnostics={undefined} access={null} axOverlay={false} onAxOverlayChange={vi.fn()} onClose={vi.fn()} />);
    await act(async () => renderTools(false));
    expect(host.textContent).toContain("시뮬레이터");
    await act(async () => renderTools(true));
    expect(host.textContent).not.toContain("시뮬레이터");
    await act(async () => root.render(<DeviceToolsPanel controls={controls} device={device("android", false)} hostDiagnostics={undefined} access={null} axOverlay={false} onAxOverlayChange={vi.fn()} onClose={vi.fn()} />));
    expect(host.textContent).toContain("에뮬레이터");
    await act(async () => root.render(<DeviceToolsPanel controls={controls} device={device("android", true)} hostDiagnostics={undefined} access={null} axOverlay={false} onAxOverlayChange={vi.fn()} onClose={vi.fn()} />));
    expect(host.textContent).not.toContain("에뮬레이터");
    const props = { environmentId, threadId: "me", device: device("ios"), state: { bootedBy: [{ hostId: "local", deviceId: "iphone", threadId: "me" }], sessions: [] } } as unknown as ComponentProps<typeof DeviceOwnership>;
    await act(async () => root.render(<DeviceOwnership {...props} />));
    expect(host.textContent).toContain("이 스레드에서 시작함");
  });
  it("shakes a simulator or emulator from the tools panel and offers no shake on a physical phone", async () => {
    const actSpy = controls.act as ReturnType<typeof vi.fn>;
    const renderTools = (platform: "ios" | "android", physical: boolean) => root.render(<DeviceToolsPanel controls={controls} device={device(platform, physical)} hostDiagnostics={undefined} access={null} axOverlay={false} onAxOverlayChange={vi.fn()} onClose={vi.fn()} />);
    for (const platform of ["ios", "android"] as const) {
      actSpy.mockClear();
      await act(async () => renderTools(platform, false));
      await act(async () => button("Shake device")?.click());
      expect(actSpy.mock.calls).toEqual([[{ type: "shake" }]]);
      await act(async () => renderTools(platform, true));
      expect(button("Shake device")).toBeUndefined();
    }
  });
  it("renders deterministic edge-gesture rail buttons only for physical iOS and dispatches the expected buttons", async () => {
    const pressButton = vi.fn();
    const renderRail = (platform: "ios" | "android", physical: boolean) =>
      root.render(
        <DeviceControlsRail
          platform={platform}
          physical={physical}
          hostKind="local"
          handle={{ pressButton, rotate: vi.fn(), inputConnected: true }}
          view={view}
          controls={controls}
          screenshotPending={false}
          onScreenshot={vi.fn()}
          toolsOpen={false}
          onTools={vi.fn()}
          onClose={vi.fn()}
          onPowerOff={vi.fn()}
        />,
      );

    await act(async () => renderRail("ios", true));
    for (const label of ["Home", "App switcher", "Control Center", "Notification Center"]) {
      const btn = button(label);
      expect(btn).toBeDefined();
      await act(async () => {
        btn?.click();
      });
    }
    expect(pressButton.mock.calls.map((call) => call[0])).toEqual([
      "home",
      "appSwitcher",
      "controlCenter",
      "notificationCenter",
    ]);

    await loadWebLocale("ko");
    await act(async () => {
      setWebLocaleForTest("ko");
      renderRail("ios", true);
    });
    expect(button("앱 전환기")).toBeDefined();
    expect(button("제어 센터")).toBeDefined();
    expect(button("알림 센터")).toBeDefined();

    await act(async () => {
      setWebLocaleForTest(null);
      renderRail("ios", false);
    });
    expect(button("Home")).toBeDefined();
    expect(button("App switcher")).toBeUndefined();
    expect(button("Control Center")).toBeUndefined();
    expect(button("Notification Center")).toBeUndefined();

    await act(async () => renderRail("android", true));
    expect(button("Home")).toBeDefined();
    expect(button("App switcher")).toBeUndefined();
    expect(button("Control Center")).toBeUndefined();
    expect(button("Notification Center")).toBeUndefined();
  });
});
