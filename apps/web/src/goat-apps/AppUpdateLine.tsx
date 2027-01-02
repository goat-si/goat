// What a person reads on the card of an app about newer versions of it. Nothing while there is nothing to say.
import { useWebT } from "../i18n/index.ts";
import type { InstalledGoatApp } from "./types.ts";
import { updateApp } from "./updateApp.ts";
import { checkForUpdates, isCheckable, offeredUpdate, updateCheckOf, useUpdateChecks } from "./updateChecks.ts";
import "./releaseUpdates.css";

const WHY = { release_not_found: "goatApps.update.noRelease", github_rate_limited: "goatApps.update.limited" } as const;
const whyOf = (error: string | undefined) =>
  error === "release_not_found" || error === "github_rate_limited" ? WHY[error] : "goatApps.update.checkFailed";

export function CheckForUpdatesButton({ app }: { readonly app: InstalledGoatApp }) {
  const t = useWebT();
  const { id } = app.manifest;
  const isBusy = useUpdateChecks(({ checking, updating }) => checking.has(id) || updating.has(id));
  if (!isCheckable(app)) return null;
  return (
    <button type="button" className="goat-app-btn-quiet" data-check-updates={id} disabled={isBusy}
      onClick={() => void checkForUpdates({ appIds: [id], force: true })}>
      {t("goatApps.update.check")}
    </button>
  );
}

export function AppUpdateLine({ app }: { readonly app: InstalledGoatApp }) {
  const t = useWebT();
  const checks = useUpdateChecks();
  const { id } = app.manifest;
  const check = updateCheckOf(app, checks), offer = offeredUpdate(app, checks);
  const isUpdating = checks.updating.has(id);
  if (check?.state === "digest_changed_warning" && check.release) {
    return <p className="goat-app-update-warning" role="alert" data-update-warning={id}>{t("goatApps.update.digestChanged", { tag: check.release.tag })}</p>;
  }
  if (offer) {
    const version = offer.kind === "release" ? offer.tag.replace(/^v/, "") : offer.commitSha.slice(0, 10);
    return (
      <div className="goat-app-update-line" role="status" data-update-available={id}>
        <strong>{t("goatApps.update.available", { version })}</strong>
        <button type="button" className="goat-app-btn-secondary" data-update-app={id} disabled={isUpdating} onClick={() => void updateApp(app, offer)}>
          {t(isUpdating ? "goatApps.update.updating" : "goatApps.actions.update")}
        </button>
      </div>
    );
  }
  if (checks.checking.has(id)) return <div className="goat-app-update-line" role="status">{t("goatApps.update.checking")}</div>;
  if (!check?.isAskedFor || (check.state !== "current" && check.state !== "unknown")) return null;
  return (
    <div className="goat-app-update-line" role="status" data-update-status={check.state}>
      {t(check.state === "current" ? "goatApps.update.current" : whyOf(check.error))}
    </div>
  );
}

/** Asks about every app at once, and says in one line what came of it. */
export function CheckAllForUpdates({ apps }: { readonly apps: readonly InstalledGoatApp[] }) {
  const t = useWebT();
  const checks = useUpdateChecks();
  if (!apps.some(isCheckable)) return null;
  const isChecking = checks.checking.size > 0;
  const count = apps.filter((app) => offeredUpdate(app, checks)).length;
  const found = count === 0 ? t("goatApps.update.checked") : count === 1 ? t("goatApps.update.countOne") : t("goatApps.update.count", { count });
  const words = { found, failed: t("goatApps.update.checkFailed") };
  return (
    <>
      <span className="goat-app-meta-quiet" role="status" data-update-outcome="">
        {isChecking ? t("goatApps.update.checking") : checks.outcome && words[checks.outcome]}
      </span>
      <button type="button" className="goat-app-btn-secondary" data-check-all-updates="" disabled={isChecking}
        onClick={() => void checkForUpdates({ force: true })}>
        {t("goatApps.update.check")}
      </button>
    </>
  );
}
