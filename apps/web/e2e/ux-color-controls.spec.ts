import { expect, test, type Locator } from "@playwright/test";
import { mkdirSync } from "node:fs";

const shots = `${process.env.HOME}/.cache/goat2/scratch/ux2_color`;
const stage = process.env.UX_COLOR_STAGE ?? "before";
mkdirSync(shots, { recursive: true });

async function neutral(locator: Locator) {
  const [color, rgb] = await locator.evaluate((el) => {
    const color = getComputedStyle(el).color;
    const ctx = document.createElement("canvas").getContext("2d")!;
    ctx.fillStyle = color; ctx.fillRect(0, 0, 1, 1);
    return [color, Array.from(ctx.getImageData(0, 0, 1, 1).data).slice(0, 3)] as const;
  });
  expect(Math.max(...rgb) - Math.min(...rgb), `neutral color: ${color}`).toBeLessThanOrEqual(15);
}

for (const theme of ["light", "dark"] as const) {
  for (const width of [768, 1440]) {
    test(`R6 connections on this network contrast ${theme} ${width}`, async ({ page }) => {
      await page.setViewportSize({ width, height: 900 });
      await page.emulateMedia({ colorScheme: theme });
      await page.goto("/?fake=1");
      type Host = { serveLanConnections(opts?: { relayless?: boolean; setting?: boolean }): void };
      await page.evaluate(() => (window as unknown as { __goat2FakeHost: Host }).__goat2FakeHost.serveLanConnections({ setting: false }));
      await page.getByRole("button", { name: /Computers,.*Open Machines settings/ }).click();
      const section = page.locator('[data-settings-page="machines"]');
      // Under ~900 px Settings drills down (UX audit R4/R10): the machine list comes first, then the picked machine.
      if (width < 900) await section.getByRole("button", { name: /This device/ }).click();
      // The live switch replaced the Planned "Let other devices connect" row and its "Reachable from" chips.
      const toggle = section.locator('[data-machine-control="lan-connections"]');
      await expect(toggle).toBeEnabled();
      await expect(toggle).toHaveAttribute("aria-checked", "false");
      const title = section.getByText("Connections on this network", { exact: true });
      const line = section.getByText(/^Machines and phones on this network connect to this one directly\./);
      await title.scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${shots}/${stage}-machines-${theme}-${width}.png` });
      for (const text of [title, line]) {
        await expect(text).toBeVisible();
        const opacity = await text.evaluate((el) => {
          let result = 1;
          for (let node: Element | null = el; node; node = node.parentElement) result *= Number(getComputedStyle(node).opacity);
          return result;
        });
        expect(opacity).toBe(1);
        const ratio = await text.evaluate((el) => {
          const ctx = document.createElement("canvas").getContext("2d")!;
          const rgba = (value: string) => { ctx.clearRect(0, 0, 1, 1); ctx.fillStyle = value; ctx.fillRect(0, 0, 1, 1); return Array.from(ctx.getImageData(0, 0, 1, 1).data); };
          const chain: Element[] = []; for (let n: Element | null = el; n; n = n.parentElement) chain.push(n);
          let bg = [255, 255, 255];
          for (const n of chain.reverse()) { const c = rgba(getComputedStyle(n).backgroundColor); bg = bg.map((v, i) => c[i]! * c[3]! / 255 + v * (1 - c[3]! / 255)); }
          const color = rgba(getComputedStyle(el).color); const fg = bg.map((v, i) => color[i]! * color[3]! / 255 + v * (1 - color[3]! / 255));
          const lum = (c: number[]) => { const v = c.map((x) => { const z = x / 255; return z <= 0.04045 ? z / 12.92 : ((z + 0.055) / 1.055) ** 2.4; }); return 0.2126*v[0]! + 0.7152*v[1]! + 0.0722*v[2]!; };
          const [a, b] = [lum(fg), lum(bg)].sort((x, y) => y - x); return (a! + 0.05) / (b! + 0.05);
        });
        expect(ratio, await text.innerText()).toBeGreaterThanOrEqual(4.5);
      }
    });
    test(`R7 chips and restore banner ${theme} ${width}`, async ({ page }) => {
      await page.setViewportSize({ width, height: 900 });
      await page.emulateMedia({ colorScheme: theme });
      await page.goto("/?fake=worktree-restore");
      const banner = page.locator('[data-status-banner="workspace"] [data-composer-banner-surface]');
      await expect(banner).toBeVisible();
      await page.screenshot({ path: `${shots}/${stage}-restore-${theme}-${width}.png` });
      await page.goto("/?fake=1NEM-1");
      const approval = page.locator('[data-sidebar-row="goat2-local:t-auth"]').getByText("Approval", { exact: true });
      await expect(approval).toBeVisible();
      const full = page.getByRole("combobox", { name: "Runtime mode" });
      await expect(full).toBeVisible();
      await page.screenshot({ path: `${shots}/${stage}-chips-${theme}-${width}.png` });
      await neutral(approval);
      await neutral(full);
      await expect(full.locator("svg").first()).toBeVisible();
      await page.goto("/?fake=worktree-restore");
      await expect(banner).toHaveAttribute("data-variant", "info");
      const tintAlpha = await banner.evaluate((el) => {
        const canvas = document.createElement("canvas"); const ctx = canvas.getContext("2d")!;
        ctx.fillStyle = getComputedStyle(el).getPropertyValue("--chat-composer-attached-tint");
        ctx.fillRect(0, 0, 1, 1); return ctx.getImageData(0, 0, 1, 1).data[3];
      });
      expect(tintAlpha).toBe(0);
      await expect(banner.locator("svg").first()).toBeVisible();
    });
    test(`R8 stop uses primary ink ${theme} ${width}`, async ({ page }) => {
      await page.setViewportSize({ width, height: 900 });
      await page.emulateMedia({ colorScheme: theme });
      await page.goto("/?fake=1NEM-1");
      const stop = page.getByRole("button", { name: "Stop", exact: true });
      await expect(stop).toBeVisible();
      await page.screenshot({ path: `${shots}/${stage}-stop-${theme}-${width}.png` });
      const [bg, ink] = await stop.evaluate((el) => [getComputedStyle(el).backgroundColor, getComputedStyle(el).getPropertyValue("--goat2-ink").trim()]);
      const expected = await stop.evaluate((el) => { const p = document.createElement("span"); p.style.color = "var(--goat2-ink)"; el.append(p); const value = getComputedStyle(p).color; p.remove(); return value; });
      expect(bg, `primary ink ${ink}`).toBe(expected);
      await expect(stop.locator("svg")).toBeVisible();
    });
  }
}
