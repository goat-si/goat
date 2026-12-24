// Point at the app: outlines the part under the pointer and reports the documented CSS hook that reaches it. Clicks do
// nothing else while it runs. The studio's own panel stays usable.
import { THEME_CSS_HOOKS, type ThemeCssHook } from "@goat2/shared/themeCssHooks";
import { APPEARANCE_GUARD_TAG } from "../AppearanceGuard.tsx";

export const STUDIO_ATTRIBUTE = "data-theme-studio";
// The Keep, review and safe mode bars answer clicks as usual, like the studio itself.
const UNTOUCHED = `[${STUDIO_ATTRIBUTE}], ${APPEARANCE_GUARD_TAG}`;

export interface InspectedPart {
  readonly element: Element;
  readonly hook: ThemeCssHook;
}

/** The nearest part a hook reaches. Where several reach the same element, the most telling one (with a value) wins. */
export function partAt(target: Element | null): InspectedPart | null {
  for (let element = target; element; element = element.parentElement) {
    const at = element;
    const hooks = THEME_CSS_HOOKS.filter((hook) => at.matches(hook.selector));
    const hook = hooks.find((candidate) => candidate.selector.includes("=")) ?? hooks[0];
    if (hook) return { element, hook };
  }
  return null;
}

export function startInspector(options: { readonly onPick: (part: InspectedPart) => void; readonly onStop: () => void }): () => void {
  const outline = document.createElement("div");
  outline.setAttribute(STUDIO_ATTRIBUTE, "outline");
  outline.setAttribute("aria-hidden", "true");
  outline.className = "theme-studio-outline";
  const name = document.createElement("span");
  outline.append(name);
  outline.hidden = true;
  document.body.append(outline);

  const inStudio = (event: Event) => event.target instanceof Element && event.target.closest(UNTOUCHED) !== null;
  const show = (part: InspectedPart | null) => {
    outline.hidden = part === null;
    if (!part) return;
    const { left, top, width, height } = part.element.getBoundingClientRect();
    outline.style.translate = `${left}px ${top}px`;
    outline.style.width = `${width}px`;
    outline.style.height = `${height}px`;
    outline.toggleAttribute("data-label-inside", top < 24);
    name.textContent = part.hook.selector;
  };
  const move = (event: PointerEvent) => show(inStudio(event) || !(event.target instanceof Element) ? null : partAt(event.target));
  const block = (event: Event) => {
    if (inStudio(event)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (event.type !== "click" || !(event.target instanceof Element)) return;
    const part = partAt(event.target);
    if (part) options.onPick(part);
  };
  const key = (event: KeyboardEvent) => {
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopImmediatePropagation();
    options.onStop();
  };
  const blocked = ["pointerdown", "pointerup", "mousedown", "mouseup", "click", "dblclick", "contextmenu"];
  window.addEventListener("pointermove", move, true);
  window.addEventListener("keydown", key, true);
  for (const type of blocked) window.addEventListener(type, block, true);
  return () => {
    outline.remove();
    window.removeEventListener("pointermove", move, true);
    window.removeEventListener("keydown", key, true);
    for (const type of blocked) window.removeEventListener(type, block, true);
  };
}
