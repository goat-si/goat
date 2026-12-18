import { act } from "react";
import { createRoot } from "react-dom/client";
import { page } from "vitest/browser";
import { expect, it } from "vitest";
import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import "../../bot-home/botHome.css";
import { ActiveWaitsPanel } from "./ActiveWaitsPanel.tsx";
import type { BotWaitsStorePort } from "./activeWaitsClient.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const FIXED_NOW = () => new Date("2026-12-18T10:00:00Z");

it("renders ActiveWaitsPanel in Light and Dark themes with crisp geometry and >= 12px typography", async () => {
  const wasDark = document.documentElement.classList.contains("dark");
  const prevScheme = document.documentElement.style.colorScheme;
  const screenshotDir = (import.meta.env.VITE_W1E_SCREENSHOT_DIR as string | undefined) ?? "";

  let waits = [
    {
      waitId: "wait_deploy_01",
      botId: "goat",
      threadId: "thr_bot_main",
      workerThreadId: "thr_worker_ci",
      kind: "url_contains",
      target: "https://status.example.com/deployments/release-2026-12-18",
      label: "Wait for production canary green",
      state: "watching",
      createdAt: "2026-12-18T09:30:00Z",
      expiresAt: "2026-12-18T11:00:00Z",
      nextPollAt: "2026-12-18T10:01:00Z",
    },
    {
      waitId: "wait_file_02",
      botId: "goat",
      threadId: "thr_bot_main",
      kind: "file_exists",
      target: "/Users/owner/workspace/dist/release-bundle.tar.gz",
      label: "Signed release artifact ready",
      state: "watching",
      createdAt: "2026-12-18T09:45:00Z",
      expiresAt: "2026-12-18T10:45:00Z",
      nextPollAt: "2026-12-18T10:00:05Z",
      lastError: "Transient permission check timeout on previous poll",
    },
  ];

  const store: BotWaitsStorePort = {
    async listWaits() {
      return {
        ok: true,
        waits,
        pendingWakes: [
          {
            waitId: "wait_proc_03",
            botId: "goat",
            threadId: "thr_bot_main",
            kind: "process_gone",
            reason: "matched",
            target: "pid 48219",
            label: "Database migration finished",
            firedAt: "2026-12-18T09:59:30Z",
            attempts: 1,
          },
        ],
      };
    },
    async cancelWait(waitId) {
      waits = waits.filter((w) => w.waitId !== waitId);
      return { ok: true, waitId, cancelled: true };
    },
  };

  const container = document.createElement("div");
  container.setAttribute("data-v1", "");
  container.style.padding = "20px";
  container.style.width = "360px";
  container.style.minHeight = "560px";
  container.style.backgroundColor = "var(--surface-well)";
  container.style.color = "var(--fg-primary)";
  document.body.style.margin = "0";
  document.body.style.backgroundColor = "var(--surface-shell)";
  document.body.append(container);
  const root = createRoot(container);

  try {
    await page.viewport(400, 620);
    await act(async () => {
      root.render(
        <div style={{ width: 292, margin: "0 auto" }}>
          <ActiveWaitsPanel
            store={store}
            botId="goat"
            connection="open"
            now={FIXED_NOW}
            onOpenThread={() => {}}
          />
        </div>,
      );
    });
    await act(async () => {
      for (let i = 0; i < 6; i += 1) await Promise.resolve();
      await new Promise((r) => requestAnimationFrame(r));
    });

    for (const theme of ["light", "dark"] as const) {
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));

      const rows = container.querySelectorAll("[data-wait-row]");
      expect(rows.length).toBe(2);
      expect(container.querySelectorAll("[data-pending-wake]").length).toBe(1);

      for (const el of container.querySelectorAll<HTMLElement>("span, button, h3, div")) {
        const text = el.textContent?.trim();
        if (!text) continue;
        const px = Number.parseFloat(getComputedStyle(el).fontSize);
        if (Number.isFinite(px) && px > 0) {
          expect(px).toBeGreaterThanOrEqual(12);
        }
      }

      if (screenshotDir) {
        await page.screenshot({ path: `${screenshotDir}/active-waits-${theme}.png` });
      }
    }
  } finally {
    await act(async () => root.unmount());
    container.remove();
    document.documentElement.classList.toggle("dark", wasDark);
    document.documentElement.style.colorScheme = prevScheme;
  }
});
