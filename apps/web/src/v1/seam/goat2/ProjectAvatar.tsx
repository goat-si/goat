// GOAT 2 seam (lane F): v1's project icon in the thread sidebar. GOAT 2 has no favicon service, so this is what v1
// ProjectFavicon.tsx draws without one (ProjectFaviconFallback): ProjectMonogram with deriveProjectIdentity(name)'s
// letters and color. A display:contents [data-v1] boundary lets v1's color classes apply without adding a box.
import { ProjectMonogram } from "../../components/ProjectMonogram.tsx";
import { deriveProjectIdentity } from "../../projectIdentity.ts";
import { V1Boundary } from "../V1Boundary.tsx";

export function ProjectAvatar({ name, className }: { name: string; className?: string }) {
  const identity = deriveProjectIdentity(name);
  return (
    <V1Boundary style={{ display: "contents" }}>
      <ProjectMonogram text={identity.monogram} color={identity.color} className={className ?? "size-4"} />
    </V1Boundary>
  );
}
