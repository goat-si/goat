import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { V1FleetScreen } from "../surfaces.shell.ts";

it("Fleet is never blank: its title, tabs, band and rows show while its code loads and do not move when it arrives", async () => {
  await page.viewport(1200, 900);
  const host = document.createElement("div");
  host.setAttribute("data-v1", "");
  host.style.cssText = "display:flex;flex-direction:column;width:1100px;height:850px";
  document.body.append(host);
  const root = createRoot(host);
  const places = () => ["h1", '[role="tablist"]', "[data-band]", "[data-fleet-loading] .goat2-skeleton-bar", "[data-fleet-loading] [aria-hidden] > :last-child"].map((selector) => {
    const { left, top, width, height } = host.querySelector(selector)!.getBoundingClientRect();
    return [left, top, width, height].map(Math.round);
  });
  const onTab = vi.fn();
  try {
    root.render(<V1FleetScreen snapshot={null} unavailable={null} live tab="table" onTab={onTab} selectedMachineId={null} onSelectMachine={() => {}}
      onOpenSettings={() => {}} cards={{}} controlBand={<div data-band="" style={{ height: 40 }} />} devicesPanel={<p />} routingPanel={<p />} />);
    await vi.waitFor(() => expect(host.firstElementChild).not.toBeNull(), { interval: 1 });
    expect(host.querySelector("[data-fleet-screen-pending]")).not.toBeNull();
    const before = places();
    (host.querySelector("#fleet-tab-routing") as HTMLButtonElement).click();
    expect(onTab).toHaveBeenCalledWith("routing");
    await vi.waitFor(() => expect(host.querySelector("[data-fleet-screen]")).not.toBeNull(), 15_000);
    expect(host.querySelector("[data-fleet-screen-pending]")).toBeNull();
    expect(places()).toEqual(before);
  } finally {
    root.unmount();
    host.remove();
  }
});
