import type { ExecutionEnvironmentPlatformOs, FileManagerRevealKind } from "@goat2/contracts";
import { webT, type useWebT } from "../../i18n/index.ts";

type WebT = ReturnType<typeof useWebT>;

export function revealInFileExplorerLabel(platform: string, t: WebT = webT): string {
  const normalized = platform.toLowerCase();
  if (normalized.includes("mac")) return t("chat.revealFinder");
  if (normalized.includes("win")) return t("chat.revealExplorer");
  return t("chat.revealFiles");
}

export function revealInFileExplorerLabelForOs(os: ExecutionEnvironmentPlatformOs, t: WebT = webT): string {
  if (os === "darwin") return t("chat.revealFinder");
  if (os === "windows") return t("chat.revealExplorer");
  return t("chat.revealFiles");
}

export function revealInFileExplorerLabelForKind(kind: FileManagerRevealKind, t: WebT = webT): string {
  if (kind === "finder") return t("chat.revealFinder");
  if (kind === "file-explorer") return t("chat.revealExplorer");
  return t("chat.revealFiles");
}
