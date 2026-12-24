export type RightPanelLauncherSurface =
  | "browser"
  | "terminal"
  | "files"
  | "diff"
  | "pullRequest"
  | "pullRequests"
  | "device"
  | "board";

export function surfaceOffered(
  offered: ReadonlySet<RightPanelLauncherSurface> | undefined,
  surface: RightPanelLauncherSurface,
): boolean {
  return offered === undefined || offered.has(surface);
}
