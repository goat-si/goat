// SPACES (Part 7 P1-26, MUX-2): the sidebar's top section, hidden with no Space and below 768pt. A click shows the
// Space; double-click renames it (locking its name); × dissolves it (threads and terminals keep running; Undo 6s).
import { useState } from "react";
import { useWebT } from "../i18n/index.ts";
import { CloseGlyph, SpaceGlyph } from "./muxIcons.tsx";
import { focusedEntity, spacePanes, spacesVisible, SPACES_MIN_VIEWPORT, type MuxEntity, type MuxSpace } from "./spaces.ts";
import { spacesStore, useSpaces, type SpacesStore } from "./spacesStore.ts";
import "./mux.css";

export function spaceDisplayName(space: MuxSpace, index: number, fallback: (n: number) => string): string {
  return space.name.trim() === "" ? fallback(index + 1) : space.name;
}

export function SpacesSection({ narrow, onShowSpace, store = spacesStore() }: {
  readonly narrow: boolean;
  /** The Space came on screen: the app opens its focused thread. */
  readonly onShowSpace: (entity: MuxEntity | null) => void;
  readonly store?: SpacesStore;
}) {
  const t = useWebT();
  const { spaces } = useSpaces(store);
  if (!spacesVisible(spaces, narrow ? SPACES_MIN_VIEWPORT - 1 : SPACES_MIN_VIEWPORT)) return null;
  return (
    <section className="goat-mux-section" data-sidebar-spaces="" aria-label={t("mux.spaces.title")}>
      <div className="goat-mux-section-header"><span>{t("mux.spaces.title")}</span></div>
      {spaces.spaces.map((space, index) => (
        <SpaceRow key={space.id} space={space} index={index} active={spaces.activeSpaceId === space.id} store={store} onShowSpace={onShowSpace} />
      ))}
    </section>
  );
}

function SpaceRow({ space, index, active, store, onShowSpace }: {
  readonly space: MuxSpace;
  readonly index: number;
  readonly active: boolean;
  readonly store: SpacesStore;
  readonly onShowSpace: (entity: MuxEntity | null) => void;
}) {
  const t = useWebT();
  const [renaming, setRenaming] = useState(false);
  const name = spaceDisplayName(space, index, (n) => t("mux.spaces.fallbackName", { n }));
  const commit = (value: string) => {
    setRenaming(false);
    store.rename(space.id, value);
  };
  if (renaming) {
    return (
      <div className="goat-mux-row-wrap">
        <input
          className="goat-mux-rename"
          aria-label={t("mux.spaces.renameInput")}
          defaultValue={space.isCustomName ? space.name : name}
          autoFocus
          onBlur={(event) => commit(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            if (event.key === "Enter") commit(event.currentTarget.value);
            if (event.key === "Escape") setRenaming(false);
          }}
        />
      </div>
    );
  }
  return (
    <div className="goat-mux-row-wrap">
      <button
        type="button"
        className="goat-mux-row"
        data-space-row={space.id}
        aria-current={active ? "true" : undefined}
        onClick={() => {
          store.activate(space.id);
          onShowSpace(focusedEntity(space));
        }}
        onDoubleClick={() => setRenaming(true)}
        onKeyDown={(event) => { if (event.key === "F2") setRenaming(true); }}
      >
        <SpaceGlyph />
        <span className="goat-mux-row-label">{name}</span>
        <span className="goat-mux-row-meta">{spacePanes(space).length}</span>
      </button>
      <button type="button" className="goat2-pane-btn goat-mux-row-action" data-size="micro" aria-label={t("mux.spaces.dissolveNamed", { name })} data-space-dissolve={space.id}
        onClick={() => {
          const result = store.dissolve(space.id);
          if (result.singleEntity) onShowSpace(result.singleEntity);
        }}>
        <CloseGlyph />
      </button>
    </div>
  );
}

