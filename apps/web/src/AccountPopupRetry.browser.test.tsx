// Settings > Account in real Chromium (#5539): a blocked sign-in tab shows the notice, and Open sign-in page opening
// the tab clears it while the sign-in stays pending. Light and dark screenshots with the app's tokens.
import "./app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import { __resetCloudAccountStoreForTests, buildFakeAccountSnapshot } from "./auth/cloudAccountClient";
import { setWebLocaleForTest } from "./i18n/index";
import { AccountSettingsMain } from "./settings/AccountSettingsPage";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const DEVICE_URL = "https://auth.trygoat.ai/device?code=PHON-1234";
const BLOCKED = "Your browser didn't open the sign-in page";
const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const loginBody = {
  provider: "google",
  deviceCode: "dev_phone",
  userCode: "PHON-1234",
  verificationUri: DEVICE_URL,
  expiresAtMs: Date.now() + 600_000,
  intervalSec: 5,
};
const anonymousStatus = {
  authenticated: false,
  authGateRequired: true,
  status: "anonymous",
  loginUrl: "https://auth.trygoat.ai",
  providers: { google: "enabled", github: "disabled" },
  account: null,
  earlyAccess: null,
};

for (const theme of ["light", "dark"] as const) {
  it(theme + ": the blocked notice clears once Open sign-in page opens the tab", async () => {
    await page.viewport(900, 760);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.style.colorScheme = theme;
    setWebLocaleForTest("en");
    __resetCloudAccountStoreForTests({
      snapshot: { ...buildFakeAccountSnapshot("auth-gate"), fakeMode: null },
      // A phone reaches the host over its LAN or tailnet address, never loopback.
      config: { baseUrl: "http://100.101.102.103:4193", token: "tok" },
      fetchImpl: async (input: RequestInfo | URL) => {
        const pathname = new URL(typeof input === "string" ? input : input.toString()).pathname;
        if (pathname === "/api/account/login") return json(loginBody);
        if (pathname === "/api/account/login/complete") return json({ error: "authorization_pending" }, 428);
        return json(anonymousStatus);
      },
    });
    const realOpen = window.open;
    const opened: string[] = [];
    let blocked = true;
    const tab = {
      closed: false,
      opener: window as unknown,
      location: { replace: (url: string) => void opened.push(url) },
      close() {
        this.closed = true;
      },
    };
    window.open = (() => (blocked ? null : tab)) as unknown as typeof window.open;
    const host = document.createElement("div");
    host.style.cssText = "width:720px;padding:24px;background:var(--goat2-canvas)";
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(<AccountSettingsMain cloudAuthEnabled />));
      await act(async () => host.querySelector<HTMLButtonElement>("[data-account-sign-in]")!.click());
      await expect.poll(() => host.querySelector("[data-account-sign-in-error]")?.textContent ?? "").toContain(BLOCKED);
      await page.screenshot({ element: host, path: "../../../.vitest/account-popup-blocked-" + theme + ".png" });

      blocked = false;
      await act(async () => host.querySelector<HTMLButtonElement>("[data-account-open-browser]")!.click());
      await expect.poll(() => (host.textContent ?? "").includes(BLOCKED)).toBe(false);
      expect(opened).toEqual([DEVICE_URL]);
      expect(tab.opener, "the sign-in page cannot reach back into GOAT").toBeNull();
      expect(host.querySelector("[data-account-device-code]")?.textContent).toBe("PHON-1234");
      expect(host.querySelector("[data-account-cancel-sign-in]")).not.toBeNull();
      await page.screenshot({ element: host, path: "../../../.vitest/account-popup-retried-" + theme + ".png" });
    } finally {
      window.open = realOpen;
      act(() => root.unmount());
      host.remove();
      __resetCloudAccountStoreForTests({ config: null });
      setWebLocaleForTest(null);
    }
  });
}

