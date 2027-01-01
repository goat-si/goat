import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { DEFAULT_CLIENT_SETTINGS } from "@goat2/contracts";
import type { FakeHost } from "./host/fakeHost";
import { DiskPressureBanner } from "./threads/StatusBanners.tsx";
import { HostProvider, loadHostFromLocation } from "./host/HostProvider";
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
for (const [scene, locale] of [["disk-usage", "en"], ["disk-usage", "ko"], ["1NEM-1", "en"]] as const) {
  it(`${scene} (${locale}): ${scene === "disk-usage" ? "announces each rise once and opens storage" : "does not announce a disk warning"}`, async () => {
    const previous = location.href;
    await loadWebLocale(locale);
    setWebLocaleForTest(locale);
    history.replaceState(null, "", `?fake=${scene}`);
    localStorage.removeItem("goat:disk-pressure-announced:" + GOAT2_ENVIRONMENT_ID);
    const settings = __setClientSettingsForTests({ ...DEFAULT_CLIENT_SETTINGS, inAppNotificationsEnabled: true, notificationMode: "notifications" });
    const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
    const add = vi.spyOn(toastManager, "add");
    const sent: { title: string; body: string; notification: EventTarget }[] = [];
    vi.stubGlobal("Notification", class extends EventTarget {
      static permission = "granted";
      constructor(title: string, options: NotificationOptions) {
        super();
        sent.push({ title, body: options.body ?? "", notification: this });
      }
      close() {}
    });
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
      await act(async () => root.render(<HostProvider value={value}><V1AppRootOverlay><V1Boundary><DiskPressureNotificationCoordinator /><DiskPressureBanner /></V1Boundary></V1AppRootOverlay></HostProvider>));
      await expect.poll(() => diskSeen).toBe(true);
      expect(add).not.toHaveBeenCalled();
      if (scene === "disk-usage") {
        await act(async () => fake.setDiskUsageSceneLevel("elevated"));
        const level = () => localStorage.getItem("goat:disk-pressure-announced:" + GOAT2_ENVIRONMENT_ID);
        await expect.poll(level).toBe("elevated");
        expect(host.querySelector('[data-status-banner="disk-full"]')).toBeNull();
        await act(async () => fake.setDiskUsageSceneLevel("critical"));
        await expect.poll(level).toBe("critical");
        expect(host.querySelectorAll('[data-status-banner="disk-full"]')).toHaveLength(1);
        const button = host.querySelector<HTMLButtonElement>('[data-status-banner-action="open-storage"]')!;
        if (locale === "ko") {
          expect(host.textContent).toContain("디스크 공간 부족");
          expect(button.textContent).toContain("공간 확보하기");
        }
        button.click();
        expect(navigate).toHaveBeenCalledWith(expect.objectContaining({ pathname: "/settings/storage", search: { scopeMachine: "" } }));
        expect(add).not.toHaveBeenCalled();
        focus.mockReturnValue(false);
        await act(async () => fake.setDiskUsageSceneLevel("critical"));
        expect(sent).toEqual([]);
        await act(async () => fake.setDiskUsageSceneLevel("ok"));
        await expect.poll(level).toBe("ok");
        await act(async () => fake.setDiskUsageSceneLevel("critical"));
        await expect.poll(() => sent.length).toBe(1);
        await act(async () => fake.setDiskUsageSceneLevel("critical"));
        expect(sent).toHaveLength(1);
        if (locale === "ko") {
          expect(sent[0]?.title).toMatch(/의 디스크 공간이 거의 다 찼어요$/);
          expect(sent[0]?.body).toContain("남았어요. 설정");
        }
        navigate.mockClear();
        sent[0]!.notification.dispatchEvent(new Event("click"));
        expect(navigate).toHaveBeenCalledWith(expect.objectContaining({ pathname: "/settings/storage", search: { scopeMachine: "" } }));
        await act(async () => fake.setDiskUsageSceneLevel("ok"));
        await expect.poll(level).toBe("ok");
        await act(async () => fake.setDiskUsageSceneLevel("elevated"));
        await expect.poll(() => sent.length).toBe(2);
        if (locale === "ko") expect(sent[1]?.title).toMatch(/의 디스크 공간이 부족해요$/);
      }
    } finally {
      await act(async () => root.unmount());
      host.remove(); installDiskUsagePort(null); installProviderPort(null); providers.dispose(); stopStatus(); value.client.close();
      settings[Symbol.dispose](); focus.mockRestore(); add.mockRestore(); vi.unstubAllGlobals();
      localStorage.removeItem("goat:disk-pressure-announced:" + GOAT2_ENVIRONMENT_ID);
      setWebLocaleForTest(null);
      history.replaceState(null, "", previous);
    }
  });
}
