import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { demoProviderEntries } from "../../../../host/fakeProviders";
import { ProviderSubagentBar } from "../../../components/chat/ProviderSubagentBar";
import { deriveProviderInstanceEntries } from "../../../providerInstances";
import { V1Boundary } from "../../V1Boundary";
import { toServerProvider } from "../providerPort";
import { V1ProviderSubagentRow } from "./V1ProviderSubagentRow";

it("matches v1's accessible status, actions, icon and container layout", () => {
  const provider = demoProviderEntries("2026-11-29T00:00:00.000Z")[0]!;
  const adapted = deriveProviderInstanceEntries([toServerProvider(provider)])[0]!;
  const open = vi.fn();
  const props = { showInstanceBadge: false, modelLabel: "Example model", effortLabel: "High", status: { status: "running" as const, startedAt: null, completedAt: null }, onOpenParent: open, actions: <button>Stop</button> };
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    flushSync(() => root.render(<V1Boundary><div data-fixture style={{ containerType: "inline-size", containerName: "composer-surface", width: 700 }}><ProviderSubagentBar {...props} provider={adapted} /></div><div data-fixture style={{ containerType: "inline-size", containerName: "composer-surface", width: 700 }}><V1ProviderSubagentRow {...props} provider={provider} /></div></V1Boundary>));
    const containers = host.querySelectorAll<HTMLElement>('[data-fixture]');
    const direct = containers[0]!;
    const seam = containers[1]!;
    expect(seam.textContent).toBe(direct.textContent);
    expect(seam.querySelector('[role="status"]')?.textContent).toBe("Example model, High subagent: Working");
    expect([...seam.querySelectorAll('[aria-hidden="true"]')].some((node) => node.textContent === "Working")).toBe(true);
    expect(seam.querySelector(".size-4")?.getBoundingClientRect().width).toBe(16);
    expect(getComputedStyle(seam.firstElementChild!.firstElementChild!).flexDirection).toBe("row");
    direct.style.width = seam.style.width = "400px";
    expect(getComputedStyle(seam.firstElementChild!.firstElementChild!).flexDirection).toBe("column");
    expect(getComputedStyle(direct.firstElementChild!.firstElementChild!).flexDirection).toBe("column");
    [...seam.querySelectorAll("button")].find((button) => button.textContent?.includes("Open parent"))!.click();
    expect(open).toHaveBeenCalledOnce();
    expect(seam.textContent).toContain("Stop");
  } finally {
    root.unmount();
    host.remove();
  }
});
