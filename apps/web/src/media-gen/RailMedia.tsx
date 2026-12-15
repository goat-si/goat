// Media Studio: the rail's Media button (mode "media").
import type { El } from "../paper/parts.tsx";
import { GalleryIcon } from "./GalleryIcon.tsx";
import "./media-rail.css";

export function RailMedia({ button }: { readonly button: El }) {
  return (
    <div {...button} className="ms-rail-item">
      <GalleryIcon className="size-[15px]" />
    </div>
  );
}
