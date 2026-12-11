// Perf-R6c in a real browser: with predictiveEcho, a terminal whose echo comes back slowly draws the keys typed since
// the last echo at the cursor, dimmed, until the host sends them back.
import { page } from "vitest/browser";
import { expect, it } from "vitest";
import { GhosttyTerminalSurface } from "./surface";

const palettes = {
  light: { foreground: { r: 36, g: 41, b: 47 }, background: { r: 255, g: 255, b: 255 }, cursor: { r: 36, g: 41, b: 47 } },
  dark: { foreground: { r: 230, g: 237, b: 243 }, background: { r: 13, g: 17, b: 23 }, cursor: { r: 230, g: 237, b: 243 } },
} as const;

const nextFrame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
// discipline-allow: test-fixed-sleep the wait is the simulated echo round trip under test, not a wait on another process
const wait = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

for (const scheme of ["light", "dark"] as const) {
  it(`draws a slow echo at the cursor until the host sends it back (${scheme})`, async () => {
    const mount = document.createElement("div");
    mount.style.cssText = "position:relative;width:400px;height:120px;overflow:hidden;";
    document.body.append(mount);
    const sent: string[] = [];
    const surface = await GhosttyTerminalSurface.create(mount, {
      theme: palettes[scheme],
      onData: (data) => { sent.push(data); },
      onResize() {},
      onSelectionChange() {},
      beforeKey: () => false,
      onLinkActivate() {},
      predictiveEcho: true,
    });
    try {
      const type = (char: string) => {
        surface.input.value = char;
        surface.input.dispatchEvent(new InputEvent("input", { data: char, inputType: "insertText" }));
      };
      surface.write("api-server $ ");
      // The first key waits for its echo: 150 ms later it confirms the line and measures the round trip.
      type("g");
      await wait(150);
      surface.write("g");
      for (const char of "it status") type(char);
      await nextFrame();
      await nextFrame();
      const prediction = surface.prediction!;
      expect(prediction.hidden).toBe(false);
      expect(prediction.textContent).toBe("it status");
      await page.screenshot({ element: mount, path: `__screenshots__/predictive-echo-${scheme}.png` });
      surface.write("it status");
      expect(prediction.hidden).toBe(true);
      expect(sent.join("")).toBe("git status");
    } finally {
      surface.dispose();
      mount.remove();
    }
  });
}
