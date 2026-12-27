
const DEFAULT_NEXT_PAGE_DISTANCE_PX = 96;

export function shouldLoadNextBranchPageAfterScroll({
  previousScrollTop,
  scrollTop,
  scrollHeight,
  clientHeight,
  distanceThreshold = DEFAULT_NEXT_PAGE_DISTANCE_PX,
}: {
  previousScrollTop: number | null;
  scrollTop: number;
  scrollHeight: number;
  clientHeight: number;
  distanceThreshold?: number;
}): boolean {
  if (previousScrollTop === null || scrollTop <= previousScrollTop) {
    return false;
  }

  return scrollHeight - scrollTop - clientHeight <= distanceThreshold;
}
