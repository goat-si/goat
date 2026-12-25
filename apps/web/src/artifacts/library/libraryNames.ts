// The page's words for an artifact's purpose and kind. A value a newer host sends shows as it came.
import type { WebTranslationKey } from "../../i18n/index.ts";

type Translate = (key: WebTranslationKey) => string;

export const ARTIFACT_PURPOSES = ["report", "plan", "design", "guide", "app", "visual", "code", "other"] as const;
const KINDS = ["html", "markdown", "svg", "mermaid", "chart_json", "code"] as const;

export function purposeName(purpose: string, t: Translate): string {
  const known = ARTIFACT_PURPOSES.find((one) => one === purpose);
  return known ? t(`artifacts.library.purpose.${known}`) : purpose;
}

export function kindName(kind: string, t: Translate): string {
  const known = KINDS.find((one) => one === kind);
  return known ? t(`artifacts.filterKind.${known}`) : kind;
}
