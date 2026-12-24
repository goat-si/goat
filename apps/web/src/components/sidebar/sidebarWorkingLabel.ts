import "../../i18n/groups/threadView.ts";
import { webT, type useWebT } from "../../i18n/index.ts";
export function sidebarWorkingLabel(
  runtimeStatus: string | undefined,
  goalActive: boolean,
  t: ReturnType<typeof useWebT> = webT,
): string {
  if (goalActive) return t("threadView.rowGoal");
  return runtimeStatus === "preparing" ? t("threadView.rowSettingUp") : t("sidebar.sections.status.working");
}
