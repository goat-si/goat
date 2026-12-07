// Compact monochrome 3-way Markdown view mode switcher (WYSIWYG [default] | Preview | Source)
// for the Right Panel Files subheader.
import { useWebT } from "../../../../i18n/index.ts";
import "./fileMarkdownWysiwyg.css";

export type MarkdownViewMode = "wysiwyg" | "preview" | "source";

export interface FileMarkdownModeSwitcherProps {
  readonly mode: MarkdownViewMode;
  readonly readOnly: boolean;
  readonly onChange: (mode: MarkdownViewMode) => void;
}

export function FileMarkdownModeSwitcher({
  mode,
  readOnly,
  onChange,
}: FileMarkdownModeSwitcherProps) {
  const t = useWebT();
  const activeMode: MarkdownViewMode = readOnly && mode === "wysiwyg" ? "preview" : mode;

  return (
    <div
      className="goat2-md-mode-seg"
      role="group"
      aria-label={t("files.markdown.modeGroupAria")}
      data-markdown-mode-switcher=""
    >
      <button
        type="button"
        className="goat2-md-mode-btn"
        data-markdown-mode-btn="wysiwyg"
        aria-pressed={activeMode === "wysiwyg"}
        disabled={readOnly}
        onClick={() => onChange("wysiwyg")}
      >
        {t("files.markdown.mode.wysiwyg")}
      </button>
      <button
        type="button"
        className="goat2-md-mode-btn"
        data-markdown-mode-btn="preview"
        aria-pressed={activeMode === "preview"}
        onClick={() => onChange("preview")}
      >
        {t("files.markdown.mode.preview")}
      </button>
      <button
        type="button"
        className="goat2-md-mode-btn"
        data-markdown-mode-btn="source"
        aria-pressed={activeMode === "source"}
        onClick={() => onChange("source")}
      >
        {t("files.markdown.mode.source")}
      </button>
    </div>
  );
}
