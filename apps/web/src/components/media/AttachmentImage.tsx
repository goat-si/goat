// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/media/AttachmentImage.tsx @916b5cc. No HEIC/TIFF decoding in GOAT 2: an attachment image is a plain img (v1's path for every other format).
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ImgHTMLAttributes } from "react";

export function AttachmentImage({ name: _name, mimeType: _mimeType, ...props }: ImgHTMLAttributes<HTMLImageElement> & { readonly name: string; readonly mimeType?: string | undefined }) {
  return <img {...props} />;
}
