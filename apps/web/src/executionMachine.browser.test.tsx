import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { DefaultMachineSection } from "./DefaultMachineSection.tsx";
import { useHostGeneralSettings } from "./generalSettingsHost.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { HostClient } from "./host/client.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { demoFleetSnapshot } from "./host/demoFleetMachines.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { memoryStorage } from "./host/outbox.ts";
import { V1I18n } from "./i18n";
import { BotWorkMachineCard } from "./settings/bot/BotWorkMachineCard.tsx";
import { CardCommandsProvider } from "./settings/bot/ui.tsx";
import { TerminalLauncher } from "./terminals/TerminalLauncher.tsx";
import "./app.css";
import "./index.css";
import "./lift-entry.css";
import "./terminals/terminals.css";

function MachineSettings() {
  const host = useHostGeneralSettings();
  return <div data-v1=""><DefaultMachineSection host={host} /></div>;
}

for (const theme of ["light", "dark"]) {
  it("shows the confirmed default across General and the launcher in " + theme, async () => {
    await page.viewport(768, 800);
    document.documentElement.classList.toggle("dark", theme === "dark");
    const host = new FakeHost(demoWorld());
    host.showFleetSnapshot(demoFleetSnapshot());
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "machines" });
    const div = document.createElement("div");
    document.body.append(div);
    const root = createRoot(div);
    try {
      await act(async () => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
        <V1I18n>
          <div style={{ display: "flex", flexDirection: "column", gap: 16, padding: 24, background: "var(--surface-well)", color: "var(--fg-primary)" }}>
            <MachineSettings />
            <CardCommandsProvider><BotWorkMachineCard botId="main" value="lidge" editable /></CardCommandsProvider>
            <TerminalLauncher variant="pane" running={[]} localName="This Mac" onOpenTerminal={vi.fn()} onOpenLocation={vi.fn()} />
          </div>
        </V1I18n>
      </HostProvider>));
      const select = () => div.querySelector<HTMLSelectElement>('select[aria-label="Default machine"]')!;
      await expect.poll(() => select()?.value).toBe("last");
      await act(async () => {
        select().value = "studio-node";
        select().dispatchEvent(new Event("change", { bubbles: true }));
      });
      await expect.poll(() => host.settingsSnapshot().defaultExecutionMachine).toBe("studio-node");
      await expect.poll(() => div.textContent).toContain("New thread on Mac Studio");
      expect(div.textContent).toContain("lidge is offline.");
      expect(div.scrollWidth).toBeLessThanOrEqual(div.clientWidth);
      const reset = div.querySelector<HTMLElement>('button[aria-label="Reset Default machine to default"]')!;
      expect(reset.scrollWidth).toBeLessThanOrEqual(reset.clientWidth);
      const badge = div.querySelector<HTMLElement>(".goat-terminals-default")!;
      expect(getComputedStyle(badge).marginInlineStart).not.toBe("0px");
    } finally {
      await act(async () => root.unmount());
      client.close();
      div.remove();
      document.documentElement.classList.remove("dark");
    }
  });
}
