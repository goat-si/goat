// The sign-in gate's Google button on a real phone viewport (Android Chrome / iOS Safari emulation: isMobile + touch)
// and on a desktop window, for the local host gate (?fake=auth-gate) and the hosted web gate (?fake=hosted-qr).
// Without a width=device-width viewport a phone lays the page out 980px wide and zooms it out, so the gate shrank
// to a fraction of the screen and its buttons sat a few pixels apart (Chrome's tap disambiguation instead of a tap).
import { expect, test, type Page } from "@playwright/test";

const VIEWPORTS = [
  { name: "phone", viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true },
  { name: "desktop", viewport: { width: 1280, height: 800 }, isMobile: false, hasTouch: false },
] as const;

const GATES = [
  { name: "local host gate", path: "/?fake=auth-gate", startsOnQr: false, opens: "popup", url: /^https:\/\/auth\.trygoat\.ai\/v1\/oauth\/google\/start\?/ },
  // The hosted scene opens on its mobile QR panel; Back shows the provider buttons.
  { name: "hosted web gate", path: "/?fake=hosted-qr", startsOnQr: true, opens: "page", url: /^https:\/\/auth\.trygoat\.ai\/v1\/oauth\/google\/web-start\?/ },
] as const;

async function googleButtonGeometry(page: Page) {
  const button = page.locator("[data-auth-gate-google]");
  await expect(button).toBeVisible();
  await expect(button).toBeEnabled();
  const box = await button.boundingBox();
  if (box === null) throw new Error("the Google button has no box");
  const layout = await page.evaluate(({ x, y }) => {
    const hit = document.elementFromPoint(x, y);
    return { innerWidth: window.innerWidth, insideButton: hit?.closest("[data-auth-gate-google]") !== null && hit !== null };
  }, { x: box.x + box.width / 2, y: box.y + box.height / 2 });
  return { box, ...layout };
}

for (const vp of VIEWPORTS) {
  for (const gate of GATES) {
    test(`${gate.name}: Continue with Google is on screen and opens sign-in from one ${vp.name} tap`, async ({ browser, baseURL }) => {
      const context = await browser.newContext({ viewport: vp.viewport, isMobile: vp.isMobile, hasTouch: vp.hasTouch, deviceScaleFactor: 1, baseURL });
      const opened: string[] = [];
      // Never reach the real auth service: record the request and answer with a stub page.
      await context.route(/^https:\/\/auth\.trygoat\.ai\//, (route) => {
        opened.push(route.request().url());
        return route.fulfill({ status: 200, contentType: "text/html", body: "<!doctype html><title>auth stub</title>" });
      });
      const page = await context.newPage();
      await page.goto(gate.path);
      if (gate.startsOnQr) {
        const back = page.getByRole("dialog", { name: "Sign in to GOAT 2" }).getByRole("button", { name: "Back" });
        if (vp.hasTouch) await back.tap();
        else await back.click();
      }
      const geometry = await googleButtonGeometry(page);
      expect(geometry.innerWidth, "the page lays out at the device width").toBe(vp.viewport.width);
      expect(geometry.box.x, "the button starts on screen").toBeGreaterThanOrEqual(0);
      expect(geometry.box.x + geometry.box.width, "the button ends on screen").toBeLessThanOrEqual(vp.viewport.width);
      expect(geometry.box.y + geometry.box.height, "the button is above the fold").toBeLessThanOrEqual(vp.viewport.height);
      expect(geometry.box.height, "a full-size touch target").toBeGreaterThanOrEqual(36);
      expect(geometry.insideButton, "nothing covers the button").toBe(true);
      const shellPadding = await page.locator("[data-cloud-auth-gate]").evaluate((el) => {
        const style = getComputedStyle(el);
        return [style.paddingTop, style.paddingRight, style.paddingBottom, style.paddingLeft].map((v) => Number.parseFloat(v));
      });
      expect(shellPadding.every((px) => px >= 24), "the gate keeps its 24px margin (and the safe areas)").toBe(true);

      const button = page.locator("[data-auth-gate-google]");
      if (gate.opens === "popup") {
        const popup = context.waitForEvent("page");
        if (vp.hasTouch) await button.tap();
        else await button.click();
        await (await popup).waitForURL(gate.url);
      } else {
        if (vp.hasTouch) await button.tap();
        else await button.click();
        await page.waitForURL(gate.url);
      }
      expect(opened.some((url) => gate.url.test(url)), "the sign-in page was requested").toBe(true);
      await context.close();
    });
  }
}
