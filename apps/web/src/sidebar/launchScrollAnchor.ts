import type { SidebarVirtualItem } from "./ThreadSidebarVirtualList.tsx";

/** A launch click can replace the scroller itself. Carry the clicked toggle's
 * row (or the last row before "+N more") across that one commit by scoped key.
 * An absolute scrollTop would drift as LegendList measures preceding rows. */
export function createLaunchScrollAnchor() {
  let anchor: { key: string; viewOffset: number } | null = null;
  return {
    capture(target: EventTarget, scroller: HTMLElement) {
      if (!(target instanceof Element)) return;
      const control = target.closest("[data-launch-group-control]");
      if (!control) return;
      const row = control.hasAttribute("data-launch-more")
        ? control.closest("li")?.previousElementSibling?.querySelector("[data-sidebar-row]")
        : control.closest("[data-thread-item]")?.querySelector("[data-sidebar-row]");
      const key = row?.getAttribute("data-sidebar-row");
      if (!row || !key) return;
      // LegendList positions the item wrapper, including the row's vertical padding.
      const item = row.closest("[data-thread-item]") ?? row;
      const snapshot = { key, viewOffset: item.getBoundingClientRect().top - scroller.getBoundingClientRect().top };
      anchor = snapshot;
      requestAnimationFrame(() => {
        if (anchor === snapshot) anchor = null;
      });
    },
    virtualPosition(items: readonly SidebarVirtualItem[]) {
      if (!anchor) return undefined;
      const index = items.findIndex((item) => item.key === anchor?.key);
      return index < 0 ? undefined : { index, viewOffset: anchor.viewOffset };
    },
    restorePlain(list: HTMLElement) {
      const scroller = list.parentElement;
      if (!anchor || !scroller) return;
      const row = list.querySelector(`[data-thread-item="${CSS.escape(anchor.key)}"]`);
      if (row) scroller.scrollTop += row.getBoundingClientRect().top - scroller.getBoundingClientRect().top - anchor.viewOffset;
    },
  };
}
