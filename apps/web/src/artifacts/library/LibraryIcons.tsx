// The library's own marks, in the artifact icons' 1.75px stroke.
const STROKE = { fill: "none", stroke: "currentColor", strokeWidth: 1.75, strokeLinecap: "round", strokeLinejoin: "round" } as const;

function mark(path: string) {
  return <svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true" focusable="false" style={{ flexShrink: 0 }}><path d={path} {...STROKE} /></svg>;
}

export const LibraryGridIcon = () => mark("M5.5 4h4A1.5 1.5 0 0 1 11 5.5v4A1.5 1.5 0 0 1 9.5 11h-4A1.5 1.5 0 0 1 4 9.5v-4A1.5 1.5 0 0 1 5.5 4ZM14.5 4h4A1.5 1.5 0 0 1 20 5.5v4a1.5 1.5 0 0 1-1.5 1.5h-4A1.5 1.5 0 0 1 13 9.5v-4A1.5 1.5 0 0 1 14.5 4ZM5.5 13h4a1.5 1.5 0 0 1 1.5 1.5v4A1.5 1.5 0 0 1 9.5 20h-4A1.5 1.5 0 0 1 4 18.5v-4A1.5 1.5 0 0 1 5.5 13ZM14.5 13h4a1.5 1.5 0 0 1 1.5 1.5v4a1.5 1.5 0 0 1-1.5 1.5h-4a1.5 1.5 0 0 1-1.5-1.5v-4a1.5 1.5 0 0 1 1.5-1.5Z");
export const LibraryListIcon = () => mark("M4 6h16M4 12h16M4 18h16");
export const LibraryClockIcon = () => mark("M12 3.5a8.5 8.5 0 1 0 0 17 8.5 8.5 0 0 0 0-17ZM12 7.5V12l3 2");
export const LibraryArchiveIcon = () => mark("M5 4.5h14A1.5 1.5 0 0 1 20.5 6v2A1.5 1.5 0 0 1 19 9.5H5A1.5 1.5 0 0 1 3.5 8V6A1.5 1.5 0 0 1 5 4.5ZM5 9.5v8a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-8M10 13.5h4");
export const LibraryBackIcon = () => mark("m14 6-6 6 6 6");
export const LibrarySearchIcon = () => mark("M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14ZM16 16l4 4");
