// What an update of an app changes, before the person agrees to it. updateConsent.ts asks.
import type { ReactNode } from "react";
import {
  AlertDialog, AlertDialogAction, AlertDialogClose, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogPopup, AlertDialogTitle,
} from "../components/ui/alert-dialog";
import { Button } from "../components/ui/button";
import "../i18n/groups/goatApps.ts";
import { useWebT } from "../i18n/index.ts";
import type { AppUpdateDiff } from "./appUpdateDiff.ts";
import { useUpdateConsent } from "./updateConsent.ts";
import "./releaseUpdates.css";

const PERMISSIONS = ["storage", "composerChip", "network", "localAgent", "bots", "externalAcp"] as const;

function Change({ kind, title, count, children }: { readonly kind: string; readonly title: string; readonly count?: number | undefined; readonly children: ReactNode }) {
  return (
    <div data-update-change={kind}>
      <dt>{title}{count === undefined ? null : <span>{count}</span>}</dt>
      <dd>{children}</dd>
    </div>
  );
}

function Changes({ diff }: { readonly diff: AppUpdateDiff }) {
  const t = useWebT();
  const named = (grants: readonly string[]) => grants.map((grant) => {
    const known = PERMISSIONS.find((each) => each === grant);
    return known ? t(`goatApps.permissions.${known}.label`) : grant === "sidecar" ? t("goatApps.update.dialog.program") : grant;
  }).join(", ");
  const lists = [
    ["addedTools", diff.addedTools], ["changedTools", diff.changedTools], ["removedTools", diff.removedTools], ["origins", diff.addedNetworkOrigins],
  ] as const;
  return (
    <dl className="goat-app-update-diff">
      {diff.pausedGrants.length > 0 ? <Change kind="paused" title={t("goatApps.update.dialog.paused")}>{named(diff.pausedGrants)}</Change> : null}
      {diff.addedPermissions.length > 0 ? <Change kind="permissions" title={t("goatApps.update.dialog.permissions")}>{named(diff.addedPermissions)}</Change> : null}
      {diff.sidecarChanged ? <Change kind="program" title={t("goatApps.update.dialog.program")}>{t("goatApps.update.dialog.programChanged")}</Change> : null}
      {lists.map(([kind, items]) => items.length > 0 ? (
        <Change key={kind} kind={kind} title={t(`goatApps.update.dialog.${kind}`)} count={items.length}>
          <span className="goat-app-mono">{items.join(", ")}</span>
        </Change>
      ) : null)}
    </dl>
  );
}

export function ReleaseUpdateDialog() {
  const t = useWebT();
  const { question, answer } = useUpdateConsent();
  if (!question) return null;
  const { name, diff } = question;
  const versions = { from: diff.fromVersion, to: diff.toVersion };
  return (
    <AlertDialog open={answer !== null} onOpenChange={(open) => { if (!open) answer?.(false); }}>
      <AlertDialogPopup backdropClassName="z-overlay" viewportClassName="z-overlay" data-release-update-dialog="">
        <AlertDialogHeader>
          <AlertDialogTitle>{t("goatApps.update.dialog.title", { name, version: diff.toVersion })}</AlertDialogTitle>
          <AlertDialogDescription className="[&:lang(ko)]:break-keep">
            {t(diff.isDowngrade ? "goatApps.update.dialog.older" : "goatApps.update.dialog.intro", versions)}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <Changes diff={diff} />
        <AlertDialogFooter>
          <AlertDialogClose render={<Button variant="outline" />}>{t("goatApps.actions.cancel")}</AlertDialogClose>
          <AlertDialogAction render={<Button />} onClick={() => answer?.(true)}>{t("goatApps.actions.update")}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogPopup>
    </AlertDialog>
  );
}
