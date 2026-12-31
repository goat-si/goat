import { ArtifactsIcon } from "../artifacts/ArtifactIcons.tsx";
import { appsMark } from "../goat-apps/appsGridMark.tsx";
import { GalleryIcon } from "../media-gen/GalleryIcon.tsx";
import type { ContentSurface } from "../rightPanelContentTabs.ts";

export function ContentTabIcon({ kind }: { readonly kind: ContentSurface["kind"] }) {
  if (kind === "artifact") return <ArtifactsIcon size={12} />;
  return kind === "media" ? <GalleryIcon className="size-3 shrink-0" /> : appsMark(12);
}
