import { createContext, useContext, useEffectEvent, useLayoutEffect } from "react";

export interface MemorySubHeader {
  readonly title: string;
  readonly backLabel: string;
  readonly onBack: () => void;
}

export interface MemorySubHeaderRegistry {
  readonly push: (id: symbol, entry: MemorySubHeader) => void;
  readonly update: (id: symbol, entry: MemorySubHeader) => void;
  readonly pop: (id: symbol) => void;
}

export const MemorySubHeaderContext = createContext<MemorySubHeaderRegistry | null>(null);

/**
 * Binds an internal Memory sub-view (Details / Editor) onto SettingsScreen's single native pinned
 * header so scrolling never moves Close/Back out of view and there is never a second stacked header.
 * Returns true when a parent SettingsScreen header owns the back control.
 */
export function useMemorySubHeader(entry: MemorySubHeader | null): boolean {
  const registry = useContext(MemorySubHeaderContext);
  const handleBack = useEffectEvent(() => {
    entry?.onBack();
  });

  const active = registry !== null && entry !== null;
  const title = entry?.title ?? "";
  const backLabel = entry?.backLabel ?? "";

  // oxlint-disable-next-line goat/react-effect-budget -- syncs the active sub-view's title and back handler into SettingsScreen's single native navigation header
  useLayoutEffect(() => {
    if (!registry || !active) return;
    const id = Symbol("memory-sub-header");
    registry.push(id, {
      title,
      backLabel,
      onBack: handleBack,
    });
    return () => {
      registry.pop(id);
    };
  }, [registry, active, title, backLabel]);

  return registry !== null;
}
