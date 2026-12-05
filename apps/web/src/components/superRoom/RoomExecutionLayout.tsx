import {
  createContext,
  useContext,
  useState,
  useEffect,
  type CSSProperties,
  type ReactNode,
} from "react";

import { RightPanelResizeHandle } from "../preview/RightPanelResizeHandle";
import { useResizableWidth, RESIZABLE_WIDTH_PROPERTY } from "../../hooks/useResizableWidth";
import { observeResize } from "../../lib/observeResize";

const ExecutionPanelContext = createContext<{
  host: HTMLDivElement | null;
  selected: string | null;
  select: (key: string | null) => void;
} | null>(null);

export function RoomExecutionLayout({ children }: { children: ReactNode }) {
  const [host, setHost] = useState<HTMLDivElement | null>(null);
  const [selected, select] = useState<string | null>(null);
  const [rowWidth, setRowWidth] = useState(0);
  const sideBySideFile = selected === "file" && rowWidth >= 672;
  // oxlint-disable-next-line goat/react-effect-budget -- Match the native window width to the preview and restore it on unmount.
  useEffect(() => {
    if (!sideBySideFile) return;
    window.desktopBridge?.setRoomFilePreviewOpen?.(true);
    return () => window.desktopBridge?.setRoomFilePreviewOpen?.(false);
  }, [sideBySideFile]);
  function measureRow(node: HTMLDivElement | null) {
    if (!node) return;
    const measure = () => setRowWidth(node.clientWidth);
    measure();
    return observeResize(node, measure);
  }
  return (
    <ExecutionPanelContext.Provider value={{ host, selected, select }}>
      <div className="@container flex min-h-0 min-w-0 flex-1">
        <div
          ref={measureRow}
          className="flex min-h-0 min-w-0 flex-1 flex-col @min-[42rem]:flex-row"
        >
          {children}
          {selected && rowWidth > 0 && (
            <RoomSidePanel
              key={selected === "file" ? "file" : "execution"}
              file={selected === "file"}
              rowWidth={rowWidth}
              setHost={setHost}
            />
          )}
        </div>
      </div>
    </ExecutionPanelContext.Provider>
  );
}

function RoomSidePanel({
  file,
  rowWidth,
  setHost,
}: {
  file: boolean;
  rowWidth: number;
  setHost: (node: HTMLDivElement | null) => void;
}) {
  const { width, handlers } = useResizableWidth({
    storageKey: file ? "goat:room-file-width" : "goat:room-execution-width",
    defaultWidth: file ? rowWidth / 2 : Math.min(384, rowWidth / 3),
    minWidth: 272,
    maxWidth: Math.max(272, rowWidth - 384),
    edge: "left",
  });
  return (
    <div
      style={{ [RESIZABLE_WIDTH_PROPERTY]: width + "px" } as CSSProperties}
      className="relative flex max-h-[45%] min-h-0 min-w-0 flex-col border-t border-border bg-background has-[div[data-panel-host]:empty]:hidden @min-[42rem]:max-h-none @min-[42rem]:w-[var(--resizable-width)] @min-[42rem]:shrink-0 @min-[42rem]:border-t-0 @min-[42rem]:border-s"
    >
      <RightPanelResizeHandle handlers={handlers} className="hidden @min-[42rem]:block" />
      <div ref={setHost} data-panel-host="" className="flex min-h-0 flex-1 flex-col" />
    </div>
  );
}

export function useExecutionPanel() {
  const panel = useContext(ExecutionPanelContext);
  if (!panel) throw new Error("Room execution details require RoomExecutionLayout");
  return panel;
}
