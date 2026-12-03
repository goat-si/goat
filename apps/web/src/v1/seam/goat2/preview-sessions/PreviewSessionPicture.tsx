// Adapted from GOAT 1 PreviewSessionThumbnail.tsx:49-66,225-293 @916b5ccc1b2.
// L3b can replace this seam with the native session frame subscription when frame authority lands.
import type { AssetResource } from "@goat/contracts";
import { MonitorIcon } from "../../../components/solar/index.tsx";
import { useWebT } from "../../../../i18n/index.ts";
import { useAssetUrls } from "../../assets/assetUrls.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { sanitizeMediaUrl } from "../timeline/assetUrl.ts";
import type { PreviewCard } from "./PreviewSessionStack.tsx";

export function PreviewSessionPicture({ card }: { readonly card: PreviewCard }) {
  const t = useWebT();
  const resources: AssetResource[] = card.imageRef ? [{ _tag: "attachment", attachmentId: card.imageRef.attachmentId, fileName: "screen.png", mimeType: card.imageRef.mimeType } as AssetResource] : [];
  const [url] = useAssetUrls(GOAT2_ENVIRONMENT_ID, resources);
  const src = sanitizeMediaUrl(card.image ?? url);
  if (src) return <img src={src} alt={card.target} className="h-full w-full object-contain" />;
  return <div className="flex size-full flex-col items-center justify-center gap-1.5 px-3 text-center text-muted-foreground text-xs"><MonitorIcon className="size-4" />{card.status !== "stopped" && <span>{t("previewSessions.noPreview")}</span>}</div>;
}
