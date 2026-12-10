// GOAT 2 seam (lane P3-Close-2): the "no preview" state for files GOAT 2 has no viewer for yet (office documents,
// archives, SQLite). Same layout and words as v1 AttachmentFilePreview.tsx's fallback for unknown formats, localized;
// the panel's subheader keeps its Save button, so the person saves the file and opens it in an app that reads it.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useWebT } from "../../../../i18n/index.ts";

export function NoFilePreview({ name }: { readonly name: string }) {
  const t = useWebT();
  const basename = name.split(/[\\/]/).at(-1) ?? "";
  const dotIndex = basename.lastIndexOf(".");
  const extension = dotIndex > 0 && dotIndex < basename.length - 1 ? basename.slice(dotIndex + 1) : null;
  return (
    <div data-no-file-preview="" className="flex min-h-0 flex-1 flex-col items-center justify-center gap-1 px-6 text-center">
      <p className="text-sm font-medium">{t("files.noPreview.title")}</p>
      <p className="max-w-sm text-xs leading-relaxed text-muted-foreground">
        {extension ? t("files.noPreview.saveToOpen", { extension }) : t("files.noPreview.saveToOpenAny")}
      </p>
    </div>
  );
}
