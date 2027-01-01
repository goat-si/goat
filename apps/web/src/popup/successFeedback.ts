import { toastManager } from "../components/ui/toast";
import { announce } from "../lib/announce";

export function confirmSuccess(title: string, findResult?: () => Element | null) {
  if (!findResult || typeof requestAnimationFrame === "undefined" || document.hidden) {
    toastManager.add({ type: "success", title });
    return;
  }
  // A completed write can precede the render or outlive its panel.
  requestAnimationFrame(() => {
    const result = findResult();
    if (result?.checkVisibility?.({ opacityProperty: true, visibilityProperty: true })) {
      const { x, y, width, height } = result.getBoundingClientRect();
      if (result.contains(document.elementFromPoint(x + width / 2, y + height / 2))) {
        announce(title);
        return;
      }
    }
    toastManager.add({ type: "success", title });
  });
}
