import "../../index.css";
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { Menu, MenuItem, MenuPopup, MenuSearchInput, MenuTrigger } from "./menu";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const cleanup: Array<() => void> = [];

afterEach(async () => {
  for (const fn of cleanup.splice(0)) await act(async () => fn());
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
  document.body.innerHTML = "";
});

for (const theme of ["light", "dark"] as const) {
  it(`keeps MenuSearchInput open during IME Escape and closes on real Escape (${theme})`, async () => {
    await page.viewport(640, 420);
    document.documentElement.classList.toggle("dark", theme === "dark");
    document.documentElement.dataset.theme = theme;

    function Harness() {
      const [open, setOpen] = useState(true);
      return (
        <div style={{ padding: 24, minHeight: "100vh", background: "var(--background)" }}>
          <Menu open={open} onOpenChange={setOpen}>
            <MenuTrigger className="rounded-md border border-border px-3 py-1.5 text-sm text-foreground">
              Filter menu
            </MenuTrigger>
            <MenuPopup>
              <MenuSearchInput aria-label="Filter items" placeholder="Search items..." />
              <MenuItem>Alpha</MenuItem>
              <MenuItem>Beta</MenuItem>
              <MenuItem>Gamma</MenuItem>
            </MenuPopup>
          </Menu>
        </div>
      );
    }

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanup.push(() => {
      root.unmount();
      host.remove();
    });

    await act(async () => {
      root.render(<Harness />);
    });

    await expect.poll(() => document.querySelector<HTMLInputElement>('input[aria-label="Filter items"]')).not.toBeNull();
    const input = document.querySelector<HTMLInputElement>('input[aria-label="Filter items"]')!;
    input.focus();

    const imeEsc = new KeyboardEvent("keydown", {
      key: "Escape",
      isComposing: false,
      bubbles: true,
      cancelable: true,
    });
    Object.defineProperty(imeEsc, "keyCode", { value: 229, configurable: true });
    await act(async () => {
      input.dispatchEvent(imeEsc);
    });
    expect(document.querySelector('[data-slot="menu-popup"]')).not.toBeNull();

    await act(async () => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    await expect.poll(() => document.querySelector('[data-slot="menu-popup"]')).toBeNull();
  });
}
