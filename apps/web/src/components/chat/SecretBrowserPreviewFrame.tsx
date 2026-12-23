// A picture of the page that asks. The page draws everything inside the frame, so the address stays outside it.
import { useWebT } from "../../i18n/index.ts";

export function SecretBrowserPreviewFrame({ origin, imageDataUrl }: { readonly origin: string; readonly imageDataUrl: string }) {
  const t = useWebT();
  return (
    <figure data-secret-preview="" className="flex min-w-0 flex-col gap-1">
      <figcaption className="flex min-w-0 flex-wrap items-center gap-x-1.5 text-xs text-muted-foreground">
        <span>{t("secret.preview.title")}</span>
        <span aria-hidden="true">·</span>
        <span data-secret-preview-origin="" className="min-w-0 break-all font-mono text-foreground">
          {origin}
        </span>
      </figcaption>
      <div className="overflow-hidden rounded-md border-[length:var(--hairline-width,1px)] border-(--border-subtle) p-1">
        <img src={imageDataUrl} alt={t("secret.preview.alt", { origin })} className="max-h-40 w-full rounded-sm object-contain" />
      </div>
    </figure>
  );
}
