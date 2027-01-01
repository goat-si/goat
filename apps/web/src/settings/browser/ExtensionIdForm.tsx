// The extension ID and the button that allows it, on the card and in the install guide.
import type { ReactNode } from "react";
import { useWebT } from "../../i18n/index.ts";
import { MUTED, text } from "../../providers/ui.tsx";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import { INPUT_STYLE, MONO_TEXT } from "../projects/styles.tsx";

export interface ExtensionIdFormProps {
  readonly inputId: string;
  readonly value: string;
  readonly placeholder?: string | null;
  readonly disabled: boolean;
  readonly onChange: (value: string) => void;
  readonly onSubmit: () => void;
  /** The submit button. */
  readonly children: ReactNode;
}

export function ExtensionIdForm({ inputId, value, placeholder, disabled, onChange, onSubmit, children }: ExtensionIdFormProps) {
  const t = useWebT();
  const imeForm = useImeSafeFormProps();
  return (
    <form
      {...imeForm}
      data-chrome-bridge-ext-id-form=""
      onSubmit={(event) => {
        event.preventDefault();
        if (!disabled) onSubmit();
      }}
      style={{ display: "flex", flexDirection: "column", gap: 6 }}
    >
      <label htmlFor={inputId} style={text(12, MUTED, 500)}>
        {t("settings.browser.bridge.extensionIdLabel")}
      </label>
      <div style={{ display: "flex", gap: 8, alignItems: "center", flexWrap: "wrap" }}>
        <input
          id={inputId}
          type="text"
          value={value}
          onChange={(event) => onChange(event.target.value)}
          placeholder={placeholder ?? t("settings.browser.bridge.extensionIdPlaceholder")}
          spellCheck={false}
          autoCapitalize="off"
          autoCorrect="off"
          style={{ ...INPUT_STYLE, ...MONO_TEXT, flex: "1 1 220px", minWidth: 0, fontSize: 12 }}
        />
        {children}
      </div>
    </form>
  );
}
