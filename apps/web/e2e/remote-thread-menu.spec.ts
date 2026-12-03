import { expect, test } from "@playwright/test";

for (const [locale, caption, renameExplanation, pinExplanation] of [
  ["en", "Not available from this machine yet. Use GOAT on Studio.", "Can't rename threads on Studio yet.", "Can't pin threads on Studio yet."],
  ["ko", "이 기기에서는 아직 사용할 수 없습니다. Studio의 GOAT에서 진행해 주세요.", "Studio의 스레드는 아직 이름을 변경할 수 없습니다.", "Studio의 스레드는 아직 고정할 수 없습니다."],
] as const) {
  test(`remote thread menu explains disabled actions (${locale})`, async ({ page }) => {
    await page.goto("/?fake=1NEM-1");
    const row = page.locator('[data-sidebar-row="goat2-local:t-billing"]').first();
    await expect(row).toBeVisible();
    await page.evaluate(async (lang) => {
      const i18n = await import("/src/i18n/index.ts");
      i18n.setWebLocaleForTest(lang);
      const fake = (window as unknown as { __goat2Fake: { cardSubs: Set<string>; world: { threads: Record<string, { card: Record<string, unknown> }> }; emit: (frame: unknown) => void } }).__goat2Fake;
      const card = { ...fake.world.threads["t-billing"].card, machine: { nodeId: "m2", name: "Studio" }, cardSeq: 5000 };
      for (const subId of fake.cardSubs) fake.emit({ type: "card_changed", subId, card });
    }, locale);
    const remoteRow = page.getByRole("button", { name: /Refactor billing webhooks/ }).filter({ hasText: "Studio" });
    await expect(remoteRow).toBeVisible();
    await remoteRow.click({ button: "right" });
    const menu = page.getByRole("menu", { name: "Context menu" });
    await expect(menu).toBeVisible();
    await expect(page.locator("#context-menu-caption")).toHaveText(caption);
    await expect(menu).toHaveAttribute("aria-describedby", "context-menu-caption");
    await expect(menu).toBeFocused();
    await page.locator("#context-menu-caption").click();
    await expect(menu).toBeFocused();
    await page.keyboard.press("1");
    await expect(menu).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(menu).toBeHidden();
    await remoteRow.click({ button: "right" });
    await expect(menu).toBeVisible();
    const rename = menu.getByRole("menuitem", { name: "Rename thread" });
    await expect(rename).toHaveAttribute("aria-disabled", "true");
    await menu.focus();
    for (let i = 0; i < await menu.getByRole("menuitem").count(); i++) {
      if (await rename.evaluate((el) => el === document.activeElement)) break;
      await page.keyboard.press("ArrowDown");
    }
    await expect(rename).toBeFocused();
    const focused = await rename.evaluate((el) => ({ outline: getComputedStyle(el).outlineStyle, width: getComputedStyle(el).outlineWidth, background: getComputedStyle(el).backgroundColor }));
    expect(focused.outline).not.toBe("none");
    expect(parseFloat(focused.width)).toBeGreaterThan(0);
    expect(focused.background).toBe("rgba(0, 0, 0, 0)");
    await rename.hover();
    expect(await rename.evaluate((el) => getComputedStyle(el).backgroundColor)).toBe(focused.background);
    const contrast = await rename.evaluate((el) => {
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 1;
      const ctx = canvas.getContext("2d")!;
      const rgb = (color: string) => {
        ctx.clearRect(0, 0, 1, 1);
        ctx.fillStyle = color;
        ctx.fillRect(0, 0, 1, 1);
        return [...ctx.getImageData(0, 0, 1, 1).data].slice(0, 3);
      };
      const luminance = (color: number[]) => color.map((n) => n / 255).map((n) => n <= 0.04045 ? n / 12.92 : ((n + 0.055) / 1.055) ** 2.4).reduce((sum, n, i) => sum + n * [0.2126, 0.7152, 0.0722][i]!, 0);
      const probe = document.createElement("div");
      probe.style.color = "var(--popover)";
      el.appendChild(probe);
      const foreground = luminance(rgb(getComputedStyle(el).color));
      const background = luminance(rgb(getComputedStyle(probe).color));
      probe.remove();
      return (Math.max(foreground, background) + 0.05) / (Math.min(foreground, background) + 0.05);
    });
    expect(contrast).toBeGreaterThanOrEqual(4.5);
    const status = page.locator('body > [role="status"]');
    for (const action of ["Enter", "Space", "click"] as const) {
      await status.evaluate((el) => { el.textContent = ""; });
      if (action === "click") await rename.click({ force: true });
      else await page.keyboard.press(action);
      await expect(status).toHaveText(renameExplanation);
      await expect(menu).toBeVisible();
    }
    await menu.getByRole("menuitem", { name: "Pin thread" }).click({ force: true });
    await expect(status).toHaveText(pinExplanation);
    await expect(menu).toBeVisible();
  });
}
