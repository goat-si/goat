// GOAT Artifacts P1-D: the rail's Artifacts button, drawn like the Paper rail items (30x30, 15px mark).
import type { El } from "../paper/parts.tsx";
import { ArtifactsIcon } from "./ArtifactIcons.tsx";

export function RailArtifacts({ button }: { readonly button: El }) {
  return (
    <div {...button} className="artifact-rail-item">
      <ArtifactsIcon size={15} />
    </div>
  );
}
