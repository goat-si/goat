import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { WelcomeShell } from "./WelcomeShell.tsx";

// A tall step starts at the top of the dialog, where the close button stands in the corner.
it("the speech bubble and the close button never touch", async () => {
  const host = document.createElement("div");
  host.setAttribute("data-v1", "");
  document.body.append(host);
  const root = createRoot(host);
  try {
    for (const className of ["", "welcome-providers", "welcome-preferences"]) {
      root.render(
        <WelcomeShell stage={2} onClose={() => {}}>
          <div className={className}><p className="welcome-bubble">Which agents would you like to connect?</p><div style={{ height: 600 }} /></div>
        </WelcomeShell>,
      );
      await vi.waitFor(() => expect(host.querySelector(".welcome-content > div")?.className).toBe(className));
      for (const [width, height] of [[1440, 900], [1024, 768], [1024, 700], [700, 900]] as const) {
        await page.viewport(width, height);
        const bubble = host.querySelector(".welcome-bubble")!.getBoundingClientRect();
        const close = host.querySelector(".welcome-close")!.getBoundingClientRect();
        const gap = Math.max(close.left - bubble.right, bubble.top - close.bottom);
        expect(gap, className + " " + width + "x" + height).toBeGreaterThanOrEqual(8);
      }
    }
  } finally {
    root.unmount();
    host.remove();
  }
});
