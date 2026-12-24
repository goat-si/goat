import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import "../onboarding/welcomeProviders.css";
import { StatusDot } from "./modelPickerStatus.tsx";
import { DotMark } from "./ui.tsx";

// Owner 2026-12-25: a missing sign-in has the colour of "needs you" everywhere, in every theme.
it("every sign-in dot has the colour of needs you, a running one and an install stay blue", async () => {
  const host = document.createElement("div");
  host.setAttribute("data-v1", "");
  document.body.append(host);
  const root = createRoot(host);
  const html = document.documentElement;
  const wasDark = html.classList.contains("dark");
  try {
    root.render(<>
      <i data-is="needs" style={{ backgroundColor: "var(--signal-needs)" }} /><i data-is="blue" style={{ backgroundColor: "var(--goat2-status-info)" }} />
      <span data-want="needs"><DotMark dot="needs" /></span>
      <span data-want="needs"><StatusDot ring="white" need="sign-in" /></span>
      <span data-want="needs"><i className="welcome-provider-signin-dot" /></span>
      <span data-want="blue"><StatusDot ring="white" need="sign-in" underWay /></span>
      <span data-want="blue"><StatusDot ring="white" need="install" /></span>
    </>);
    await vi.waitFor(() => expect(host.querySelectorAll("[data-want]")).toHaveLength(5));
    const color = (element: Element) => getComputedStyle(element).backgroundColor;
    for (const dark of [false, true]) for (const contrast of [false, true]) {
      html.classList.toggle("dark", dark);
      html.setAttribute("data-high-contrast", String(contrast));
      expect(color(host.querySelector('[data-is="needs"]')!)).not.toBe(color(host.querySelector('[data-is="blue"]')!));
      for (const dot of host.querySelectorAll("[data-want]"))
        expect(color(dot.firstElementChild!), dot.innerHTML).toBe(color(host.querySelector('[data-is="' + dot.getAttribute("data-want") + '"]')!));
    }
  } finally {
    html.classList.toggle("dark", wasDark);
    html.removeAttribute("data-high-contrast");
    root.unmount();
    host.remove();
  }
});
