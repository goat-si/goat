import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { expect } from "@playwright/test";
import { goat, show, test } from "./support/goatApps.ts";

const FORM = `<!doctype html><title>Form</title><textarea></textarea><script>
  const field = document.querySelector("textarea");
  addEventListener("beforeunload", (event) => { if (field.value) event.preventDefault(); });
</script>`;
const ASKED = "asked on the popup, GOAT is there. ";
const TEXT = 'document.querySelector("textarea").value';

// Only the desktop app has popups of websites.
if (process.env.GOAT2_E2E_WINDOW === "electron") test("a website popup with unsaved input is asked about before GOAT stops anything, and Cancel leaves everything as it was", async ({ page, rig }) => {
  const site = createServer((_, answer) => { answer.setHeader("content-type", "text/html").end(FORM); });
  await new Promise<void>((done) => { site.listen(0, "127.0.0.1", done); });
  const url = "http://127.0.0.1:" + (site.address() as AddressInfo).port + "/", notes = join(rig.dir, "asked");
  const inPage = (path: string, script: string) => rig.desktop!.evaluate(({ webContents }, [address, code]) =>
    webContents.getAllWebContents().find((one) => one.getURL() === address)?.executeJavaScript(code!, true), [url + path, script]);
  /** Somebody answers each question with this button. The note says where it was, and whether GOAT was still on screen. */
  const answers = (response: number) => rig.desktop!.evaluate(({ BrowserWindow, dialog }, [path, button, site]) => {
    const answer = (on: unknown) => {
      const isOnPopup = on instanceof BrowserWindow && on.isVisible() && on.webContents.getURL() === site + "popup";
      const isShown = BrowserWindow.getAllWindows().some((one) => one.isVisible() && !one.webContents.getURL().startsWith(site));
      process.getBuiltinModule("fs").appendFileSync(path, (isOnPopup ? "asked on the popup, " : "asked elsewhere, ") + (isShown ? "GOAT is there. " : "GOAT is gone. "));
      return button;
    };
    Object.assign(dialog, { showMessageBox: async (on: unknown) => ({ response: answer(on), checkboxChecked: false }), showMessageBoxSync: answer });
  }, [notes, response, url] as const);
  const noted = () => readFileSync(notes, { encoding: "utf8", flag: "a+" });
  try {
    await rig.agent([], { title: "Form" });
    await goat(page, rig);
    await page.getByRole("button", { name: "Threads" }).first().click();
    await show(page, "Form");
    await page.getByRole("button", { name: "Toggle right panel", pressed: false }).click();
    await page.getByRole("button", { name: /^Browser/ }).first().click();
    await page.getByPlaceholder("Search or enter URL").fill(url);
    await page.keyboard.press("Enter");
    await expect.poll(() => inPage("", 'Boolean(open("/popup", "popup", "width=420,height=320"))')).toBe(true);
    await expect.poll(() => inPage("popup", TEXT + ' = "Not sent yet."')).toBe("Not sent yet.");

    await answers(1);
    await rig.desktop!.evaluate(({ app }) => { app.quit(); });
    await expect.poll(noted).not.toBe("");
    // Long enough for a host that is on its way out.
    await page.waitForTimeout(3_000).catch(() => undefined);
    expect({
      asked: noted(), text: await inPage("popup", TEXT), host: await fetch(rig.base).then(() => "runs", () => "stopped"),
      isWindowThere: await page.getByRole("button", { name: "Toggle right panel" }).isVisible().catch(() => false),
    }).toEqual({ asked: ASKED, text: "Not sent yet.", host: "runs", isWindowThere: true });

    await answers(0);
    await rig.quitDesktop();
    // The popup closes at the end without a second question.
    expect(noted()).toBe(ASKED + ASKED);
  } finally {
    // GOAT stays open for good when somebody always cancels.
    if (rig.desktop) await answers(0).catch(() => undefined);
    site.close();
  }
});
