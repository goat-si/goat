import { useWebT } from "../../i18n/index";
// GOAT 1 PullRequestGhosts.tsx:40-45,382-396 @ 916b5ccc1b2: candidate-loading subset.
import "../../motion/microMotion.css";
import { cn } from "../../lib/utils";
const META_WIDTHS = ["w-2/5", "w-1/3", "w-2/5", "w-1/4", "w-1/3", "w-2/5", "w-1/3"];
function GhostBar({ className }: { className?: string | undefined }) { return <span aria-hidden className={cn("block h-3 rounded-md bg-muted-foreground/15", className)} />; }
export function PullRequestPeopleGhost({ rows = 4 }: { rows?: number }) {
  const t = useWebT();
  return <div role="status" aria-busy="true" aria-label={t("pullRequestPanel.loadingPeople")} data-goat-skeleton-delay="" className="space-y-1 p-1">{Array.from({ length: rows }, (_, index) => <div key={index} className="flex h-7 items-center gap-2 rounded-md px-2"><GhostBar className="size-4 rounded-full" /><GhostBar className={META_WIDTHS[index % META_WIDTHS.length]} /></div>)}</div>;
}
