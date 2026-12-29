import type { El } from "../paper/parts.tsx";
import { ArtifactsIcon } from "./ArtifactIcons.tsx";

export function RailArtifacts({ button }: { readonly button: El }) {
  return (
    <div {...button} className="artifact-rail-item">
      <ArtifactsIcon size={15} />
    </div>
  );
}
