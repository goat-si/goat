// Asks before a hazardous paste goes to a terminal: why it is risky, and the start of the text with its control
// characters made visible. Cancel has the focus, so Enter or Space right after the paste sends nothing.
import { terminalPastePreview, type PasteHazardKind, type PasteHazardReport } from "@goat2/client";
import { useRef, useState } from "react";
import {
  AlertDialog,
  AlertDialogClose,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogPopup,
  AlertDialogTitle,
} from "~/components/ui/alert-dialog";
import { Button } from "~/components/ui/button";
import { formatBytes } from "~/lib/formatBytes.ts";
import type { PasteChoice } from "./ghostty/surface";
import "../i18n/groups/terminalPaste.ts";
import { useWebT } from "../i18n/index.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";

const HAZARD_KEYS = {
  nul_byte: "terminalPaste.hazard.nul_byte",
  bracketed_paste_escape: "terminalPaste.hazard.bracketed_paste_escape",
  dangerous_control: "terminalPaste.hazard.dangerous_control",
  multiline_unbracketed: "terminalPaste.hazard.multiline_unbracketed",
  large_payload: "terminalPaste.hazard.large_payload",
} as const satisfies Record<PasteHazardKind, string>;

export function TerminalPasteConfirmModal({
  report,
  onChoice,
}: {
  /** The paste in question; null closes the dialog. */
  readonly report: PasteHazardReport | null;
  readonly onChoice: (choice: PasteChoice) => void;
}) {
  const t = useWebT();
  const cancelRef = useRef<HTMLButtonElement>(null);
  // The text stays while the dialog fades out.
  const [shown, setShown] = useState(report);
  if (report !== null && report !== shown) setShown(report);
  if (shown === null) return null;
  const preview = terminalPastePreview(shown.text);
  return (
    <AlertDialog
      open={report !== null}
      onOpenChange={(open, details) => {
        if (open) return;
        // Escape that ends an IME composition is not an answer.
        if (details.event instanceof KeyboardEvent && isImeComposingEvent(details.event)) details.cancel();
        else onChoice("cancel");
      }}
      onOpenChangeComplete={(open) => {
        if (!open) setShown(null);
      }}
    >
      <AlertDialogPopup initialFocus={cancelRef} data-terminal-paste-confirm="">
        <AlertDialogHeader>
          <AlertDialogTitle>{t("terminalPaste.title")}</AlertDialogTitle>
          <AlertDialogDescription className="tabular-nums">
            {t("terminalPaste.summary", {
              lines: shown.lineCount,
              size: formatBytes(shown.byteLength),
            })}
          </AlertDialogDescription>
          <ul className="mt-1 list-disc break-keep space-y-1 text-foreground text-sm leading-relaxed">
            {shown.hazards.map((kind) => (
              <li key={kind} className="ms-4">{t(HAZARD_KEYS[kind])}</li>
            ))}
          </ul>
          <pre
            aria-label={t("terminalPaste.preview")}
            className="mt-2 max-h-48 min-h-0 select-text overflow-auto overscroll-contain whitespace-pre-wrap break-all rounded-[10px] border border-(--goat2-overlay-divider) bg-(--surface-code-well) px-3 py-2 font-mono text-foreground text-xs leading-relaxed [font-variant-ligatures:none]"
            dir="ltr"
            role="region"
            tabIndex={0}
          >
            {preview.parts.map((part, index) =>
              part.control ? (
                <span key={index} className="font-semibold text-sm text-warning-foreground leading-none">
                  {part.text}
                </span>
              ) : (
                part.text
              ),
            )}
          </pre>
          {preview.truncated ? (
            <p className="text-muted-foreground text-xs">{t("terminalPaste.previewCut")}</p>
          ) : null}
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogClose render={<Button ref={cancelRef} variant={shown.canSanitize ? "outline" : "default"} />}>
            {t("terminalPaste.cancel")}
          </AlertDialogClose>
          <Button variant="outline" onClick={() => onChoice("paste")}>
            {t("terminalPaste.paste")}
          </Button>
          {shown.canSanitize ? (
            <Button onClick={() => onChoice("sanitize")}>{t("terminalPaste.clean")}</Button>
          ) : null}
        </AlertDialogFooter>
      </AlertDialogPopup>
    </AlertDialog>
  );
}
