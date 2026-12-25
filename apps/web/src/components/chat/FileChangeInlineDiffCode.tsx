// Lazy-loaded @pierre/diffs renderer for FileChangeInlineDiff (kept out of the static import graph so Node unit
// tests importing surfaces.ts never eagerly evaluate @pierre/diffs/worker/worker.js?worker).
import { FileDiff } from "@pierre/diffs/react";
import type { FileDiffMetadata } from "@pierre/diffs";
import { DiffWorkerPoolProvider } from "../DiffWorkerPoolProvider.tsx";
import { DIFF_SURFACE_THEME_UNSAFE_CSS, resolveDiffThemeName } from "../../lib/diffRendering.ts";
import { PREFERRED_HIGHLIGHTER } from "../../lib/syntaxHighlighting.ts";
import "../../i18n/groups/mediaView.ts";

export default function FileChangeInlineDiffCode(props: {
  readonly file: FileDiffMetadata;
  readonly resolvedTheme: "light" | "dark";
}) {
  return (
    <DiffWorkerPoolProvider>
      <FileDiff
        fileDiff={props.file}
        options={{
          collapsed: false,
          diffStyle: "unified",
          disableFileHeader: true,
          hunkSeparators: "simple",
          theme: resolveDiffThemeName(props.resolvedTheme),
          preferredHighlighter: PREFERRED_HIGHLIGHTER,
          unsafeCSS: DIFF_SURFACE_THEME_UNSAFE_CSS,
        }}
      />
    </DiffWorkerPoolProvider>
  );
}
