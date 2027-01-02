import type { useWebT } from "../i18n/index.ts";

const PERMISSIONS = ["storage", "composerChip", "network", "localAgent", "bots", "externalAcp"] as const;

/** The grants of an app as a person knows them from its permissions. */
export const grantNames = (t: ReturnType<typeof useWebT>, grants: readonly string[]) => grants.map((grant) => {
  const known = PERMISSIONS.find((each) => each === grant);
  return known ? t(`goatApps.permissions.${known}.label`) : grant === "sidecar" ? t("goatApps.update.dialog.program") : grant;
}).join(", ");
