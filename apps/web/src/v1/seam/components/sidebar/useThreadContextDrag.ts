// Seam (lane F, wp8 / thread sidebar): replaces v1 apps/web/src/components/sidebar/useThreadContextDrag.ts @916b5cc. Dragging a thread into the composer as context is not in GOAT 2 yet; the row gets v1's "disabled" answer (no pointer handler).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { PointerEvent as ReactPointerEvent } from "react";
import type { ScopedThreadRef } from "@goat/contracts";

export function useThreadContextDragHandle(_input: {
  readonly threadKey: string;
  readonly title: string;
  readonly disabled: boolean;
  readonly refs?: ReadonlyArray<ScopedThreadRef>;
  readonly unrestricted?: boolean;
}): { onPointerDown: (event: ReactPointerEvent<Element>) => void } | undefined {
  return undefined;
}
