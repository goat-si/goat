// A focused control in Media stays where it is and shows its ring. The focus selectors had lost their own rule and shared
// the prompt bar's, which moved a focused row to the bottom of the page and made it ignore the pointer.
import "../app.css";
import "./media-studio.css";
import { afterEach, expect, it } from "vitest";
import { userEvent } from "vitest/browser";

afterEach(() => {
  document.body.innerHTML = "";
});

it("keeps a control in place and rings it when the keyboard reaches it", async () => {
  document.body.innerHTML =
    '<div style="padding: 40px"><button class="ms-row">Images</button><button class="ms-icon-btn">Close</button><button class="ms-chip">Auto</button><button class="ms-generate">Generate</button></div>';
  const controls = [...document.querySelectorAll<HTMLElement>("button")];
  const resting = controls.map((el) => el.getBoundingClientRect().toJSON());
  for (const [index, el] of controls.entries()) {
    await userEvent.tab();
    expect(document.activeElement).toBe(el);
    const style = getComputedStyle(el);
    expect([el.className, style.position, style.pointerEvents, style.outlineStyle, style.outlineWidth]).toEqual([el.className, "static", "auto", "solid", "2px"]);
    expect(el.getBoundingClientRect().toJSON()).toEqual(resting[index]);
  }
});
