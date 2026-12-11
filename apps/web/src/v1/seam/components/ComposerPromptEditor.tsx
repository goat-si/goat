// Thin seam bridge for v1 apps/web/src/components/ComposerPromptEditor.tsx (@916b5ccc1b2).
// Used exclusively by verbatim-lifted SettingsFontPreviews.tsx (PromptFontPreview) to render an editable
// TipTap preview backed by GOAT 2's ComposerPromptEditor while honoring --font-composer / --font-sans
// and --font-size-prompt CSS custom properties live.
import type { ClipboardEvent, RefObject } from "react";
import type { ServerProviderSkill } from "@goat2/contracts";
import { cn } from "../../lib/utils";
import {
  ComposerPromptEditor as Goat2ComposerPromptEditor,
  type ComposerEditorHandle,
} from "../goat2/composer/ComposerPromptEditor";

export type ComposerPromptEditorHandle = ComposerEditorHandle;

export interface ComposerPromptEditorProps {
  readonly ariaLabel?: string;
  readonly editorRef?: RefObject<ComposerPromptEditorHandle | null>;
  readonly value: string;
  readonly cursor?: number;
  readonly contextRecords?: ReadonlyArray<unknown>;
  readonly skills?: ReadonlyArray<ServerProviderSkill>;
  readonly disabled?: boolean;
  readonly placeholder: string;
  readonly className?: string;
  readonly onChange: (nextValue: string, nextCursor: number) => void;
  readonly onPaste?: (event: ClipboardEvent<HTMLElement>) => void;
}

export function ComposerPromptEditor({
  ariaLabel,
  editorRef,
  value,
  disabled,
  placeholder,
  className,
  onChange,
}: ComposerPromptEditorProps) {
  return (
    <Goat2ComposerPromptEditor
      ref={editorRef}
      {...(ariaLabel !== undefined ? { ariaLabel } : {})}
      value={value}
      disabled={disabled ?? false}
      placeholder={placeholder}
      className={cn(
        "[font-family:var(--font-composer,var(--font-sans))] text-[length:var(--font-size-prompt,var(--text-sm))] leading-normal",
        className,
      )}
      onChange={(nextValue) => onChange(nextValue, nextValue.length)}
      onSubmit={() => {}}
    />
  );
}
