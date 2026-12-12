// Where the Spaces store persists this window's Spaces (spacesStore.ts). Its own module so the entry can tell whether a
// restored Space holds a terminal pane (components/deferredThreadTerminals.tsx) without loading the Spaces store.
export const SPACES_STORAGE_KEY = "goat:spaces:v1";
