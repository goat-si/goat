// Seam (G20) for v1 apps/web/src/components/sidebar/SidebarViewToggles.tsx @916b5ccc1b2:
// Activity sidebar view toggle is not yet mounted in GOAT 2.
export function useSidebarActivityToggle(): {
  readonly supported: boolean;
  readonly activityActive: boolean;
  readonly toggleActivity: () => Promise<void>;
} {
  return {
    supported: false,
    activityActive: false,
    toggleActivity: async () => {},
  };
}
