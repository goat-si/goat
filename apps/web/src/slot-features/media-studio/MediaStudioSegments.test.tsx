// @vitest-environment jsdom
// The Media choices use the shared segmented control and keep their radio roles, names and picks; what the model decides
// for itself is text.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { ChoiceChips, RatioOptions } from "./MediaStudioOptions.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let teardown: Array<() => void> = [];
afterEach(() => {
  for (const fn of teardown.splice(0)) fn();
});

function render(node: ReactNode) {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  act(() => root.render(node));
  teardown.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return host;
}

it("draws count, quality and ratio with the shared segmented control", () => {
  const onCount = vi.fn();
  const onRatio = vi.fn();
  const host = render(
    <>
      <ChoiceChips label="Count" options={[1, 2, 3]} value={2} format={(n) => `×${n}`} onPick={onCount} />
      <RatioOptions ratios={["1:1", "16:9"]} value="1:1" onPick={onRatio} />
    </>,
  );
  const [count, ratio] = [...host.querySelectorAll<HTMLElement>('.goat2-segmented[role="radiogroup"]')];
  expect(count?.getAttribute("aria-label")).toBe("Count");
  const counts = [...count!.querySelectorAll<HTMLButtonElement>('.goat2-segment[role="radio"]')];
  expect(counts.map((b) => [b.textContent, b.getAttribute("aria-checked")])).toEqual([["×1", "false"], ["×2", "true"], ["×3", "false"]]);
  act(() => counts[2]!.click());
  expect(onCount).toHaveBeenCalledWith(3, false);
  const ratios = [...ratio!.querySelectorAll<HTMLButtonElement>('.goat2-segment[role="radio"]')];
  expect(ratios.map((b) => b.dataset["mediaRatio"])).toEqual(["1:1", "16:9"]);
  act(() => ratios[1]!.click());
  expect(onRatio).toHaveBeenCalledWith("16:9", false);
});

it("says what the model decides as quiet text that takes the focus for its reason", () => {
  const host = render(<ChoiceChips label="Quality" options={[]} value={null} onPick={() => undefined} />);
  const group = host.querySelector('[data-media-option-unavailable][role="group"]');
  expect(group?.getAttribute("aria-label")).toBe("Quality");
  const fact = group!.querySelector<HTMLButtonElement>("button")!;
  expect(fact.textContent).toBe("Auto");
  expect(fact.className).toBe("ms-option-fact");
  expect(fact.getAttribute("aria-disabled")).toBe("true");
  expect(fact.getAttribute("aria-label")).toBe("Quality: Set by the model");
  expect(host.querySelector(".goat2-segmented, .goat2-segment")).toBeNull();
});
