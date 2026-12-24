// Compact monochrome 3-way Markdown view mode switcher (WYSIWYG [default] | Preview | Source)
// for the Right Panel Files subheader.
import { CodeIcon, EyeIcon, PencilIcon } from "../components/solar";
import { HintTooltip } from "../HintTooltip";
import { useWebT } from "../i18n/index.ts";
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
      className="goat2-segmented shrink-0"
      role="group"
      aria-label={t("files.markdown.modeGroupAria")}
      data-markdown-mode-switcher=""
    >
      {([
        ["wysiwyg", t("files.markdown.mode.wysiwyg"), PencilIcon],
        ["preview", t("files.markdown.mode.preview"), EyeIcon],
        ["source", t("files.markdown.mode.source"), CodeIcon],
      ] as const).map(([value, label, Icon]) => (
        <HintTooltip key={value} label={label}>
          <button
            type="button"
            className="goat2-md-mode-btn goat2-segment whitespace-nowrap"
            data-markdown-mode-btn={value}
            aria-label={label}
            aria-pressed={activeMode === value}
            disabled={readOnly && value === "wysiwyg"}
            onClick={() => onChange(value)}
          >
            <Icon aria-hidden className="hidden size-3.5 @max-md/file-header:block" />
            <span className="@max-md/file-header:hidden">{label}</span>
          </button>
        </HintTooltip>
      ))}
    </div>
  );
}
