import { useState, type CSSProperties, type ReactNode } from "react";
import { computeVirtualWindow } from "./fleetHelpers";

export interface FleetVirtualListProps<T> {
  readonly items: readonly T[];
  readonly rowHeight: number;
  readonly maxViewportHeight?: number | undefined;
  readonly overscan?: number | undefined;
  readonly as?: "div" | "ul" | undefined;
  readonly listRole?: string | undefined;
  readonly listStyle?: CSSProperties | undefined;
  readonly renderItem: (item: T, index: number) => ReactNode;
}

export function FleetVirtualList<T>(props: FleetVirtualListProps<T>) {
  const {
    items,
    rowHeight,
    maxViewportHeight = 520,
    overscan = 3,
    as = "div",
    listRole,
    listStyle,
    renderItem,
  } = props;
  const [scrollTop, setScrollTop] = useState(0);
  const windowSlice = computeVirtualWindow(
    items.length,
    scrollTop,
    maxViewportHeight,
    rowHeight,
    overscan,
  );
  const visible = windowSlice.virtualized
    ? items.slice(windowSlice.startIndex, windowSlice.endIndex)
    : items;

  const content = (
    <>
      {windowSlice.topSpacerHeight > 0 ? (
        as === "ul" ? (
          <li aria-hidden style={{ height: windowSlice.topSpacerHeight, listStyle: "none", padding: 0, margin: 0 }} />
        ) : (
          <div aria-hidden style={{ height: windowSlice.topSpacerHeight }} />
        )
      ) : null}
      {visible.map((item, offset) => renderItem(item, windowSlice.startIndex + offset))}
      {windowSlice.bottomSpacerHeight > 0 ? (
        as === "ul" ? (
          <li aria-hidden style={{ height: windowSlice.bottomSpacerHeight, listStyle: "none", padding: 0, margin: 0 }} />
        ) : (
          <div aria-hidden style={{ height: windowSlice.bottomSpacerHeight }} />
        )
      ) : null}
    </>
  );

  if (!windowSlice.virtualized) {
    if (as === "ul") {
      return (
        <ul
          data-fleet-virtualized="false"
          data-fleet-total-count={items.length}
          data-fleet-rendered-count={visible.length}
          style={listStyle}
        >
          {content}
        </ul>
      );
    }
    return (
      <div
        role={listRole}
        data-fleet-virtualized="false"
        data-fleet-total-count={items.length}
        data-fleet-rendered-count={visible.length}
        style={listStyle}
      >
        {content}
      </div>
    );
  }

  const scrollStyle: CSSProperties = {
    maxHeight: maxViewportHeight,
    overflowY: "auto",
    width: "100%",
    boxSizing: "border-box",
  };

  if (as === "ul") {
    return (
      <div
        data-fleet-virtual-viewport=""
        data-fleet-virtualized="true"
        data-fleet-total-count={items.length}
        data-fleet-rendered-count={visible.length}
        onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
        style={scrollStyle}
      >
        <ul style={listStyle}>{content}</ul>
      </div>
    );
  }

  return (
    <div
      data-fleet-virtual-viewport=""
      data-fleet-virtualized="true"
      data-fleet-total-count={items.length}
      data-fleet-rendered-count={visible.length}
      onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
      role={listRole === "rowgroup" ? listRole : undefined}
      style={listRole === "rowgroup" ? { ...scrollStyle, overflowX: "hidden", scrollbarGutter: "stable" } : scrollStyle}
    >
      <div role={listRole === "rowgroup" ? undefined : listRole} style={listStyle}>{content}</div>
    </div>
  );
}
