// The composer footer's Media Studio button: opens the Media page (the studio no longer docks inside the chat).
import { useWebT } from "../i18n/index.ts";
import { MediaStudioIcon } from "./icons.tsx";
import { HintButton } from "./HintButton.tsx";
import { openMediaStudio } from "./studio.ts";

export function MediaStudioTrigger({ disabled = false }: { readonly disabled?: boolean | undefined }) {
  const t = useWebT();
  return (
    <HintButton
      type="button"
      data-media-gen-trigger="true"
      aria-label={t("mediaGen.studio.trigger")}
      hint={t("mediaGen.studio.trigger")}
      disabled={disabled}
      onClick={() => openMediaStudio()}
      className="inline-flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted/60 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40"
    >
      <MediaStudioIcon className="size-3.5" />
    </HintButton>
  );
}
