import { useWebT } from "~/i18n/index";
import "~/motion/microMotion.css";
import { Skeleton } from "../ui/skeleton";

export function WorkHistorySkeleton() {
  const t = useWebT();
  return (
    <div role="status" aria-busy="true" className="px-1 pb-1 pt-3">
      <span className="sr-only">{t("thread.agentActivityLoading")}</span>
      <div className="space-y-2" data-goat-skeleton-delay="">
        {[0, 1, 2].map((index) => (
          <div key={index} className="flex items-center gap-2" aria-hidden="true">
            <Skeleton className="size-3 shrink-0" />
            <Skeleton
              shape="pill"
              className={index === 0 ? "h-2.5 w-2/5" : index === 1 ? "h-2.5 w-3/5" : "h-2.5 w-1/3"}
            />
          </div>
        ))}
      </div>
    </div>
  );
}
