// @vitest-environment jsdom
// The device panel, its live view and controls, and the errors of device requests in the interface language.
import { DeviceHostId, DeviceId, ThreadId, type DeviceServiceState } from "@goat2/contracts";
import { scopeThreadRef } from "@goat2/client/scoped-refs";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, createElement, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { DeviceAndroidFoldControls } from "../components/device/DeviceAndroidFoldControls";
import { DeviceDuoControls } from "../components/device/DeviceDuoControls";
import { DeviceDuoViewport } from "../components/device/DeviceDuoViewport";
import { DeviceLoadingView } from "../components/device/DeviceLoadingView";
import { DevicePanel } from "../components/device/DevicePanel";
import { DevicePhoneViewport } from "../components/device/DevicePhoneViewport";
import { platformSetupStatus } from "../components/device/DeviceSetup";
import { DeviceStreamView } from "../components/device/DeviceStreamView";
import { androidFoldViewAtom } from "../components/device/deviceHubAtoms";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { loadWebLocale, setWebLocaleForTest, webT } from "../i18n/index.ts";
import { AppAtomRegistryProvider, appAtomRegistry } from "../rpc/atomRegistry";
import { EMPTY_DEVICE_STATE } from "../state/device";
import { DEVICE_ERROR_KEYS } from "./deviceErrorReader";
import { deviceErrorText } from "./deviceErrorText";
import { resolvePhoneUnavailableReason } from "./deviceStreamLayout";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  session: null as unknown,
  access: { httpBase: "http://127.0.0.1:49201/api/device-hub", wsBase: "ws://127.0.0.1:49201/api/device-hub", query: { hostId: "local" }, credentials: false },
  devices: null as unknown,
}));
vi.mock("../components/device/mountDeviceViewer", () => ({ mountDeviceViewer: () => () => undefined }));
vi.mock("../components/device/deviceStreamSession", async (importOriginal) => {
  const { Atom } = await import("effect/reactivity");
  return { ...(await importOriginal<object>()), deviceStreamSessionAtom: () => Atom.make(() => mocks.session) };
});
vi.mock("~/state/device", async (importOriginal) => ({
  ...(await importOriginal<object>()),
  useDeviceHubAccess: () => mocks.access,
  useThreadDeviceProjectId: () => undefined,
  useDeviceState: () => ({ state: mocks.devices, loaded: true, error: null, refresh: () => undefined }),
}));

const HOST = DeviceHostId.make("local");
const DEVICE = DeviceId.make("SIM-1");
const threadRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("t1"));

let root: Root | null = null;
function mount(node: ReactElement): HTMLElement {
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() => root?.render(createElement(AppAtomRegistryProvider, null, node)));
  return host;
}
const names = (host: HTMLElement) => [...host.querySelectorAll("[aria-label]")].map((node) => node.getAttribute("aria-label"));

beforeAll(() => loadWebLocale("ko"));
beforeEach(() => {
  setWebLocaleForTest("ko");
  mocks.devices = EMPTY_DEVICE_STATE;
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
});

function stream(state: Record<string, unknown>) {
  const call = () => undefined;
  mocks.session = {
    stream: new Proxy({}, { get: () => call }),
    canvas: document.createElement("canvas"),
    setFrameListener: call, setDirectFrameSink: call, setControlRejectedListener: call, markPhoneUnavailable: call, reconnect: call,
    state: {
      status: "streaming", detail: undefined, hasFrame: true, screen: { width: 390, height: 844, orientation: "portrait" }, mjpegUrl: null, mjpegGeneration: 0,
      input: { connected: true }, duoControl: { pending: false, requested: null, error: null }, phoneUnavailable: false, ...state,
    },
  };
  return mount(createElement(DeviceStreamView, {
    environmentId: GOAT2_ENVIRONMENT_ID, platform: "ios", deviceId: DEVICE, hostId: HOST, visible: true, allowPhoneView: true,
  }));
}

it("shows the live view's input state in Korean", () => {
  const host = stream({ input: { connected: false, detail: "socket closed" } });
  expect(names(host)).toEqual(expect.arrayContaining(["iOS 시뮬레이터 화면", "기기 텍스트 입력"]));
  expect(host.textContent).toContain("입력 연결이 끊겨 다시 연결하는 중… (socket closed)");
  expect(host.textContent).toContain("평면");
  act(() => setWebLocaleForTest("en"));
  expect(host.textContent).toContain("Input disconnected (socket closed), reconnecting…");
});

it("shows a failed stream in Korean", () => {
  const host = stream({ status: "error", hasFrame: false });
  expect(host.textContent).toContain("스트림이 중단됐어요.");
  expect(host.textContent).toContain("다시 연결");
});

it("lists devices with Korean actions", () => {
  mocks.devices = {
    ...EMPTY_DEVICE_STATE, hostStatus: "ready", onboardingCompleted: true, hosts: [],
    devices: [{ id: DEVICE, hostId: HOST, platform: "ios", name: "iPhone 17", version: "27.0", booted: true }],
    bootingDevices: [{ name: "iPad", threadId: "t1" }],
  };
  const host = mount(createElement(DevicePanel, {
    mode: "embedded", threadRef, visible: true, onDismissSetup: () => undefined,
    surface: { id: "device", kind: "device" } as Parameters<typeof DevicePanel>[0]["surface"],
  }));
  expect(host.textContent).toContain("iPad 시작 중… 1분 정도 걸릴 수 있어요.");
  expect(host.textContent).toContain("이 기기 · 27.0");
  expect(names(host)).toEqual(expect.arrayContaining(["iPhone 17 지우기", "iPhone 17 중지", "iPhone 17 열기"]));
  const erase = host.querySelector<HTMLButtonElement>('[aria-label="iPhone 17 지우기"]');
  act(() => erase?.click());
  expect(names(host)).toContain("iPhone 17 지우기 확인");
});

it("names the 3D views, the fold controls and the loading steps in Korean", () => {
  const key = "fold-ko";
  appAtomRegistry.set(androidFoldViewAtom(key), { fold: { supported: true, posture: "opened", hingeAngle: 180 }, angle: 180 });
  const viewer = { source: document.createElement("canvas") } as never;
  const host = mount(createElement("div", null,
    createElement(DeviceAndroidFoldControls, {
      access: mocks.access as never, deviceKey: key, deviceId: "d", visible: true, enabled: false, screenWidth: 1, screenHeight: 1, renewAccess: async () => null,
    }),
    createElement(DeviceDuoControls, {
      screen: { width: 1, height: 1, orientation: "landscape_left", hingeAngle: 180 } as never,
      state: { pending: false, requested: null, error: "Device is disconnected." }, enabled: true, onCommand: () => undefined,
    }),
    createElement(DeviceLoadingView, { name: "iPhone", stage: "opening", message: "" }),
    createElement(DeviceLoadingView, { name: "iPhone", stage: "stream", message: "" }),
    createElement(DevicePhoneViewport, viewer),
    createElement(DeviceDuoViewport, viewer),
  ));
  expect(names(host)).toEqual(expect.arrayContaining([
    "Android 접기 제어", "기기 접기", "기기 펼치기", "iPhone Duo 거치 자세", "접힘 모양", "접힘", "펼침", "기기 자세", "노트북 거치", "텐트 거치",
    "기기 연결이 끊겼어요.", "2단계 중 1단계: 기기 열기", "2단계 중 2단계: 영상 연결",
  ]));
  expect(names(host).filter((name) => name?.startsWith("조작할 수 있는 3D"))).toHaveLength(2);
});

it("words platform checks and 3D limits with the translator it is given", () => {
  expect(platformSetupStatus(EMPTY_DEVICE_STATE as DeviceServiceState, "ios", webT).message).toBe("iOS 지원을 찾지 못했어요.");
  const limits = { isDuo: false, supportsHingeAngle: undefined, phoneUnavailable: false, mjpegUrl: null, axOverlay: false };
  expect(resolvePhoneUnavailableReason({ ...limits, phoneUnavailable: true }, webT)).toBe("이 브라우저에서는 3D를 사용할 수 없어요");
  expect(resolvePhoneUnavailableReason({ ...limits, axOverlay: true }, webT)).toBe("3D를 사용하려면 손쉬운 사용 프레임을 끄세요");
});

it("translates each fixed device error, keeps other text, and matches the text its source still throws", () => {
  const web = resolve(import.meta.dirname, "..");
  const sources = ["state/device.ts", "state/deviceRequestError.ts", "../../../packages/goat2-client/runtime/device/duoControl.ts"]
    .map((file) => readFileSync(resolve(web, file), "utf8")).join("\n");
  for (const message of Object.keys(DEVICE_ERROR_KEYS)) {
    expect(sources, message).toContain(JSON.stringify(message));
    expect(deviceErrorText(message)).toMatch(/[가-힣]/);
  }
  expect(deviceErrorText("xcrun failed")).toBe("xcrun failed");
  setWebLocaleForTest("en");
  for (const message of Object.keys(DEVICE_ERROR_KEYS)) expect(deviceErrorText(message)).toBe(message);
});
