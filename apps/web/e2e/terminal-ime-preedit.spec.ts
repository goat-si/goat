import { expect, test } from "@playwright/test";
import type { FakeHost } from "../src/host/fakeHost.ts";

// IME composition (Korean, Japanese, Chinese) is drawn in the terminal's own grid until it commits, then sent once.
interface TerminalTestWindow extends Window {
  __goat2Fake?: Pick<FakeHost, "terminals">;
  __terminalPaints?: string[];
  __typed?: string[];
}

const input = 'textarea[aria-label="Terminal input"]';
const drawer = "[data-thread-terminal-drawer]:visible";
const painted = (text: string) => (window as TerminalTestWindow).__terminalPaints?.some((line) => line.includes(text)) ?? false;

test("shows a Korean composition at the cursor and sends it once on commit", async ({ page }, testInfo) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.addInitScript(() => {
    const paints: string[] = [];
    (window as TerminalTestWindow).__terminalPaints = paints;
    const fill = CanvasRenderingContext2D.prototype.fillText;
    CanvasRenderingContext2D.prototype.fillText = function (text, x, y, maxWidth) {
      if (this.canvas.closest("[data-thread-terminal-drawer]")) {
        if (paints.length >= 1024) paints.shift();
        paints.push(text);
      }
      if (maxWidth === undefined) fill.call(this, text, x, y);
      else fill.call(this, text, x, y, maxWidth);
    };
  });
  await page.goto("/?fake=1NEM-1");
  await page.getByTestId("sidebar-settled-shelf-toggle").click();
  await page.locator('[data-sidebar-row="goat2-local:t-copy"][data-testid=sidebar-row-card]').click();
  await page.keyboard.press("ControlOrMeta+j");
  const terminal = page.locator(drawer);
  await expect(terminal.locator(input)).toHaveCount(1);
  await expect.poll(() => page.evaluate(painted, "GOAT demo terminal")).toBe(true);
  await page.evaluate(() => {
    const window_ = window as TerminalTestWindow;
    const terminals = window_.__goat2Fake!.terminals;
    const handleInput = terminals.input;
    window_.__typed = [];
    terminals.input = function (message) {
      if (message.type === "terminal_input") window_.__typed!.push(message.data);
      return handleInput.call(this, message);
    };
  });
  const typed = () => page.evaluate(() => (window as TerminalTestWindow).__typed!.join(""));
  await terminal.locator(input).focus();
  await page.keyboard.type("echo ");
  await expect.poll(typed).toBe("echo ");

  const compose = (type: string, data: string) =>
    terminal.locator(input).evaluate(
      (element, event) => {
        if (event.type === "compositionend") (element as HTMLTextAreaElement).value = event.data;
        element.dispatchEvent(new CompositionEvent(event.type, { data: event.data, bubbles: true }));
      },
      { type, data },
    );
  await compose("compositionstart", "");
  await compose("compositionupdate", "ㅎ");
  await compose("compositionupdate", "하");
  await compose("compositionupdate", "한");
  const preedit = terminal.locator(".goat-ghostty-preedit");
  // Captured before the assertions, so a build that draws nothing still leaves its picture.
  await page.screenshot({ path: testInfo.outputPath("terminal-ime-composing.png"), clip: (await terminal.boundingBox()) ?? undefined });
  await expect.poll(() => page.evaluate(painted, "한")).toBe(true);
  // The element over the grid keeps the text for the grid and is not shown beside it.
  await expect(preedit).toHaveText("한");
  await expect(preedit).toBeHidden();
  expect(await typed()).toBe("echo ");

  await compose("compositionend", "한");
  await expect(preedit).toHaveText("");
  await page.evaluate(() => void ((window as TerminalTestWindow).__terminalPaints!.length = 0));
  await expect.poll(typed).toBe("echo 한");
  await page.keyboard.press("Enter");
  await expect.poll(() => page.evaluate(painted, "한")).toBe(true);
  await page.screenshot({ path: testInfo.outputPath("terminal-ime-committed.png"), clip: (await terminal.boundingBox()) ?? undefined });
  expect(errors).toEqual([]);
});

