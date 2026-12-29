// The panel header still offers Save so unsupported files can open in another app.
import { useWebT } from "../../i18n/index.ts";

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
