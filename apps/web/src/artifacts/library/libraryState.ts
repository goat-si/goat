// What the person chose on the Artifacts page. It outlives the page, so coming back shows the same view of the library;
// the layout and the order also outlive the window.
import { useSyncExternalStore } from "react";
import type { ArtifactLibrarySort } from "../../host/artifacts.ts";
import type { LibraryChoice } from "./libraryModel.ts";

export type LibraryLayout = "grid" | "list";

export interface LibraryState extends LibraryChoice {
  /** The search field's text; query follows it once typing pauses. */
  readonly typed: string;
  readonly layout: LibraryLayout;
}

const STORAGE_KEY = "goat2:artifacts:library";
const SEARCH_DELAY_MS = 180;
const SORTS: readonly ArtifactLibrarySort[] = ["updated", "created", "title"];
const EVERYTHING = { view: "all", query: "", typed: "", in: "title", kind: "", purpose: "", project: null, machine: "" } as const satisfies Partial<LibraryState>;

function saved(): Pick<LibraryState, "layout" | "sort"> {
  let raw: { readonly layout?: unknown; readonly sort?: unknown } = {};
  try {
    raw = (JSON.parse(window.localStorage.getItem(STORAGE_KEY) ?? "{}") as typeof raw | null) ?? {};
  } catch {
    // Storage can be unavailable or hold something else; the defaults apply.
  }
  return { layout: raw.layout === "list" ? "list" : "grid", sort: SORTS.find((sort) => sort === raw.sort) ?? "updated" };
}

let state: LibraryState | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;
const listeners = new Set<() => void>();

export function readLibraryState(): LibraryState {
  state ??= { ...EVERYTHING, ...saved() };
  return state;
}

export function setLibraryState(change: Partial<LibraryState>): void {
  const before = readLibraryState();
  state = { ...before, ...change };
  if (state.layout !== before.layout || state.sort !== before.sort) {
    try {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify({ layout: state.layout, sort: state.sort }));
    } catch {
      // The choice still holds for this window.
    }
  }
  for (const listener of listeners) listener();
}

function stopSearchTimer(): void {
  if (timer !== null) clearTimeout(timer);
  timer = null;
}

/** Text typed in the search field; composing: an input method is still building it. */
export function typeLibrarySearch(typed: string, composing: boolean): void {
  stopSearchTimer();
  setLibraryState({ typed });
  if (composing) return;
  if (typed.trim() === "") setLibraryState({ query: "" });
  else timer = setTimeout(() => { timer = null; setLibraryState({ query: typed.trim() }); }, SEARCH_DELAY_MS);
}

/** Drops the search and every filter; the view stays. */
export function clearLibraryFilters(): void {
  stopSearchTimer();
  setLibraryState({ ...EVERYTHING, view: readLibraryState().view });
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}

export function useLibraryState(): LibraryState {
  return useSyncExternalStore(subscribe, readLibraryState, readLibraryState);
}
