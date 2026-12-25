import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import * as P from "../paper/parts.tsx";
import { WorkspaceStatusBannerFallback } from "./workspaceParts.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup = async () => {};
afterEach(() => cleanup());

// discipline-allow: test-fixed-sleep a few frames so the fake host's state reaches React and the layout, no fake child
const settle = () => act(async () => { await new Promise((resolve) => setTimeout(resolve, 60)); });

async function mount(width: number) {
  const fake = new FakeHost(demoWorld());
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;inset:0 auto auto 0;height:600px;width:" + width + "px";
  document.body.append(host);
  const root = createRoot(host);
  const clicks: string[] = [];
  const button = (name: string) => <button type="button" data-probe={name} style={{ height: 28, width: 80 }} onClick={() => clicks.push(name)}>{name}</button>;
  cleanup = async () => { await act(async () => root.unmount()); host.remove(); client.close(); };
  await act(async () => root.render(
    <HostProvider value={{ client, desktop: false, build: null, now: () => new Date("2026-12-06T01:15:00Z") }}>
      <P.Frame top={<><P.TopBar>{null}</P.TopBar><WorkspaceStatusBannerFallback /></>} rail={<div style={{ width: 44 }}>{button("rail")}</div>}
        sidebar={<div style={{ width: 236 }}>{button("search")}</div>} main={<div style={{ display: "flex", flex: 1, justifyContent: "space-between" }}>{button("back")}{button("tab")}</div>} />
    </HostProvider>,
  ));
  await settle();
  const probe = (name: string) => host.querySelector<HTMLElement>("[data-probe='" + name + "']")!;
  /** What a real pointer hits in the middle of the control. */
  const hit = (name: string) => { const at = probe(name).getBoundingClientRect(); return document.elementFromPoint(at.x + at.width / 2, at.y + at.height / 2); };
  return { fake, host, probe, hit, settle };
}

for (const width of [1440, 768]) {
  it("the lost connection takes its own row and covers no control at " + width, async () => {
    const page = await mount(width);
    expect(page.host.querySelector("[data-status-banner]")).toBeNull();
    page.fake.drop();
    await page.settle();
    const banner = page.host.querySelector<HTMLElement>("[data-status-banner='host-crash']")!;
    expect(banner).not.toBeNull();
    for (const name of ["rail", "search", "back", "tab"]) {
      expect(page.hit(name), name).toBe(page.probe(name));
      expect(page.probe(name).getBoundingClientRect().top, name).toBeGreaterThanOrEqual(banner.getBoundingClientRect().bottom);
    }
    const reconnect = banner.querySelector<HTMLElement>("[data-status-banner-action='reconnect']")!;
    const at = reconnect.getBoundingClientRect();
    expect(document.elementFromPoint(at.x + at.width / 2, at.y + at.height / 2)).toBe(reconnect);
  });
}

it("the page moves once, not with every turn between lost and reconnecting", async () => {
  const page = await mount(560);
  const top = () => page.probe("back").getBoundingClientRect().top;
  const before = top();
  page.fake.drop();
  await page.settle();
  const lost = top();
  expect(lost).toBeGreaterThan(before);
  (page.fake as unknown as { setState(state: "connecting"): void }).setState("connecting");
  await page.settle();
  expect(page.host.querySelector("[data-workspace-status-banner-fallback] > div:first-child [data-status-banner]")?.getAttribute("data-status-banner")).toBe("reconnecting");
  expect(top()).toBe(lost);
});
