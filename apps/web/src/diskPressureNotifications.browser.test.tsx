import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import type { FakeHost } from "./host/fakeHost";
import { loadHostFromLocation } from "./host/HostProvider";
import { hostProviderPort } from "./providers/hostProviderPort";
import { DiskPressureNotificationCoordinator } from "./components/DiskPressureNotificationCoordinator";
import { toastManager } from "./components/ui/toast";
import { __setClientSettingsForTests } from "./hooks/useSettings";
import { installDiskUsagePort } from "./diskUsage";
import { installProviderPort } from "./providerPort";
import { GOAT2_ENVIRONMENT_ID } from "./environment";
import { V1AppRootOverlay } from "./V1AppRootOverlay";
import { V1Boundary } from "./V1Boundary";
import { setV1Navigator } from "./surfaces";
import { loadWebLocale, setWebLocaleForTest } from "./i18n/index.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
for (const scene of ["disk-usage", "1NEM-1"] as const) {
  it(`${scene}: ${scene === "disk-usage" ? "announces each rise once and opens storage" : "does not announce a disk warning"}`, async () => {
    const previous = location.href;
    history.replaceState(null, "", `?fake=${scene}`);
    localStorage.removeItem("goat:disk-pressure-announced:" + GOAT2_ENVIRONMENT_ID);
    const settings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, inAppNotificationsEnabled: true });
    const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
    const add = vi.spyOn(toastManager, "add");
    const navigate = vi.fn();
    setV1Navigator(navigate);
    const value = await loadHostFromLocation();
    const fake = (window as Window & { __goat2Fake?: FakeHost }).__goat2Fake;
    if (!fake) throw new Error("Fake host not exposed for scene");
    if (scene === "disk-usage") fake.setDiskUsageSceneLevel("ok");
    let diskSeen = false;
    const stopStatus = value.client.watchHostStatus((status) => { if (status !== null) diskSeen = true; });
    const providers = hostProviderPort(value.client);
    installProviderPort(providers as unknown as Parameters<typeof installProviderPort>[0]);
    installDiskUsagePort({ watch: (cb) => value.client.watchHostStatus(cb) });
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<V1AppRootOverlay><V1Boundary><DiskPressureNotificationCoordinator /></V1Boundary></V1AppRootOverlay>));
      await expect.poll(() => diskSeen).toBe(true);
      expect(add).not.toHaveBeenCalled();
      if (scene === "disk-usage") {
        await act(async () => fake.setDiskUsageSceneLevel("elevated"));
        await expect.poll(() => add.mock.calls.length).toBe(1);
        await act(async () => fake.setDiskUsageSceneLevel("elevated"));
        expect(add).toHaveBeenCalledTimes(1);
        await act(async () => fake.setDiskUsageSceneLevel("critical"));
        await expect.poll(() => add.mock.calls.length).toBe(2);
        await act(async () => fake.setDiskUsageSceneLevel("critical"));
        expect(add).toHaveBeenCalledTimes(2);
        expect(String(add.mock.calls[1]?.[0].description)).toContain("Settings › Memory & Storage › Storage");
        const action = add.mock.calls[1]?.[0].actionProps;
        if (!action?.onClick) throw new Error("Missing Free up space action");
        expect(action.children).toBe("Free up space");
        action.onClick(new MouseEvent("click") as unknown as import("react").MouseEvent<HTMLButtonElement>);
        expect(navigate).toHaveBeenCalledWith(expect.objectContaining({ pathname: "/settings/storage" }));
      }
    } finally {
      await act(async () => root.unmount());
      host.remove(); installDiskUsagePort(null); installProviderPort(null); providers.dispose(); stopStatus(); value.client.close();
      settings[Symbol.dispose](); focus.mockRestore(); add.mockRestore();
      localStorage.removeItem("goat:disk-pressure-announced:" + GOAT2_ENVIRONMENT_ID);
      history.replaceState(null, "", previous);
    }
  });
}

it("disk-usage: the warning and its button speak the chosen language", async () => {
  const previous = location.href;
  history.replaceState(null, "", "?fake=disk-usage");
  localStorage.removeItem("goat:disk-pressure-announced:" + GOAT2_ENVIRONMENT_ID);
  await loadWebLocale("ko");
  setWebLocaleForTest("ko");
  const settings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, inAppNotificationsEnabled: true });
  const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const add = vi.spyOn(toastManager, "add");
  setV1Navigator(vi.fn());
  const value = await loadHostFromLocation();
  const fake = (window as Window & { __goat2Fake?: FakeHost }).__goat2Fake;
  if (!fake) throw new Error("Fake host not exposed for scene");
  fake.setDiskUsageSceneLevel("ok");
  let diskSeen = false;
  const stopStatus = value.client.watchHostStatus((status) => { if (status !== null) diskSeen = true; });
  const providers = hostProviderPort(value.client);
  installProviderPort(providers as unknown as Parameters<typeof installProviderPort>[0]);
  installDiskUsagePort({ watch: (cb) => value.client.watchHostStatus(cb) });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(<V1AppRootOverlay><V1Boundary><DiskPressureNotificationCoordinator /></V1Boundary></V1AppRootOverlay>));
    await expect.poll(() => diskSeen).toBe(true);
    await act(async () => fake.setDiskUsageSceneLevel("elevated"));
    await expect.poll(() => add.mock.calls.length).toBe(1);
    await act(async () => fake.setDiskUsageSceneLevel("critical"));
    await expect.poll(() => add.mock.calls.length).toBe(2);
    const [low, critical] = add.mock.calls.map((call) => call[0]);
    expect(low?.title).toMatch(/의 디스크 공간이 부족해요$/);
    expect(critical?.title).toMatch(/의 디스크 공간이 거의 다 찼어요$/);
    expect(String(critical?.description)).toMatch(/^.+ 중 .+ 남았어요\. 설정 › 메모리 및 저장소 › 저장 공간에서 GOAT가 정리할 수 있는 항목을 볼 수 있어요\.$/);
    expect(critical?.actionProps?.children).toBe("공간 확보하기");
  } finally {
    await act(async () => root.unmount());
    host.remove(); installDiskUsagePort(null); installProviderPort(null); providers.dispose(); stopStatus(); value.client.close();
    settings[Symbol.dispose](); focus.mockRestore(); add.mockRestore();
    setWebLocaleForTest(null);
    localStorage.removeItem("goat:disk-pressure-announced:" + GOAT2_ENVIRONMENT_ID);
    history.replaceState(null, "", previous);
  }
});
