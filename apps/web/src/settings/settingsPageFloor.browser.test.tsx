// Settings pages with cards sit on the page floor. A page that paints its own lighter ground hides its white cards.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { DEFAULT_UI, UiStore, useUi } from "../ui-state/uiState.ts";
import { SettingsRouteContent } from "./SettingsRouteContent.tsx";

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  setWebLocaleForTest(null);
});

function Settings({ store }: { readonly store: UiStore }) {
  const [ui, setUi] = useUi(store);
  const [settingsHash, setSettingsHash] = useState("");
  return (
    <div style={{ height: "100vh", width: "100vw", display: "flex", overflow: "hidden" }}>
      <SettingsRouteContent ui={ui} setUi={setUi} rail={null} renderTopBar={(title) => <div>{title}</div>}
        responsiveSidebar={{ effectiveOpen: true, overlayOpen: false, closeOverlay: () => {} }} wrapFrameSidebar={(content) => content}
        settingsHash={settingsHash} setSettingsHash={setSettingsHash} railCustomized={false} rows={[]} cards={{}}
        memoryReviewPending={false} recoveryRoute={ui.settingsPath ?? "/settings/general"} />
    </div>
  );
}

for (const name of ["keybindings", "storage", "developer", "about", "appearance"]) {
  it("shows the page floor behind the cards of Settings " + name, async () => {
    await page.viewport(1280, 800);
    setWebLocaleForTest("en");
    const client = new HostClient(new FakeHost(demoWorld()), { outbox: memoryStorage(), cache: null, demo: "test" });
    const store = new UiStore({ ...DEFAULT_UI, mode: "settings", settingsPath: "/settings/" + name }, null);
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}><Settings store={store} /></HostProvider>);
    cleanups.push(() => { root.unmount(); client.close(); host.remove(); });

    const settings = () => host.querySelector<HTMLElement>('[data-settings-page="' + name + '"]');
    await expect.poll(settings, { timeout: 15_000 }).not.toBeNull();
    const well = settings()?.closest<HTMLElement>("[data-main-well]");
    expect(well?.dataset["floor"]).toBe("page");
    const grounds: string[] = [];
    for (let el = settings(); el && el !== well; el = el.parentElement) grounds.push(getComputedStyle(el).backgroundColor);
    expect(new Set(grounds)).toEqual(new Set(["rgba(0, 0, 0, 0)"]));
  });
}
