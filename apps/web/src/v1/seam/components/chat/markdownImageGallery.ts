// Seam (goat2_chat_media_parity S1): lifted and adapted from GOAT 1
// apps/web/src/components/chat/markdownImageGallery.ts @98ff572b9c2.
// Collects all registered images within the enclosing turn/gallery/markdown container so
// clicking any inline image opens a swipeable lightbox gallery starting at that image.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { mediaKindFromPath } from "@goat/shared/mediaPreview";
import { mediaUrlReference } from "../../../../../../../packages/v1/client-runtime/src/mediaReference.ts";
import { resolveExternalWebLinkHost } from "../../../components/chat/externalLinkContextMenu.ts";
import { resolveProtocolRelativeMediaUrl } from "../../../components/media/mediaContent.ts";
import type { ExpandedImageItem, ExpandedImagePreview } from "./ExpandedImagePreview.tsx";

export const markdownImageItems = new WeakMap<Element, ExpandedImageItem>();

export function markdownImageGallery(
  element: Element,
  selected: ExpandedImageItem,
  routeUrl?: ((url: string) => unknown) | null,
): ExpandedImagePreview {
  const fallbackParent = element.closest("[data-markdown-image-expand]")?.parentElement ?? null;
  const scope =
    element.closest("[data-turn-media-gallery]") ??
    element.closest("[data-image-gallery]") ??
    element.closest(".chat-markdown") ??
    (fallbackParent &&
    fallbackParent !== document.body &&
    fallbackParent !== document.documentElement
      ? fallbackParent
      : null);
  const images: ExpandedImageItem[] = [];
  let index = -1;
  for (const image of scope?.querySelectorAll("img") ?? []) {
    const registered = markdownImageItems.get(image);
    if (!registered) continue;
    const link = image.closest("a");
    const href = link?.getAttribute("href") ?? "";
    if (link && mediaKindFromPath(href) !== "image") continue;
    const routed =
      resolveExternalWebLinkHost(href) === null
        ? null
        : routeUrl
          ? (routeUrl(href) as { readonly _tag?: string; readonly url?: string } | null | undefined)
          : ({ _tag: "Open", url: resolveProtocolRelativeMediaUrl(href) } as const);
    const linkedSource = routed?._tag === "Open" && typeof routed.url === "string" ? routed.url : null;
    const reference = mediaUrlReference(href);
    const item: ExpandedImageItem = linkedSource
      ? {
          ...registered,
          src: linkedSource,
          originalUrl: href,
          actionsSource: {
            kind: "image" as const,
            name: registered.name,
            src: linkedSource,
            ...(reference ? { reference } : {}),
          },
        }
      : registered;
    if (
      image === element ||
      (!markdownImageItems.has(element) && index < 0 && item.src === selected.src)
    ) {
      index = images.length;
      images.push(selected);
    } else {
      images.push(item);
    }
  }
  return index < 0 ? { images: [selected], index: 0 } : { images, index };
}

/**
 * Widens the single-image preview of an image in an expanded tool row to the images its group
 * viewed. Built from the group's entries: its thumbnail strip can be virtualized out of the DOM.
 */
export function workGroupImageGallery(
  viewedImages: ReadonlyArray<{ readonly path: string; readonly item: ExpandedImageItem | null }>,
  clickedPath: string | null,
  preview: ExpandedImagePreview,
): ExpandedImagePreview {
  const selected = preview.images[preview.index];
  if (preview.images.length !== 1 || !selected) return preview;
  const images: ExpandedImageItem[] = [];
  let index = -1;
  for (const viewed of viewedImages) {
    if (viewed.path === clickedPath) {
      index = images.length;
      images.push(selected);
    } else if (viewed.item) {
      images.push(viewed.item);
    }
  }
  return index < 0 ? preview : { images, index };
}
