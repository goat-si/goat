// The part of a secret request card that GOAT itself vouches for: which machine gets the value, how it travels, which site
// it is for and whether the agent can read it. Nothing the agent wrote may be rendered here.
import type { SecretAgentAccess, SecretRouteState } from "@goat2/client/secret-request-presentation";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { cn } from "../lib/utils";
import type { SecretRequestActions } from "../dock/useSecretRequestActions.ts";
import { CircleAlertIcon, LockIcon } from "../components/solar";
import { Button } from "../components/ui/button";
import { QUIET_CARD_BUTTON } from "../dock/requestCardStyles.ts";

const ROUTE_KEYS: Readonly<Record<SecretRequestActions["badge"]["tier"], WebTranslationKey>> = {
  checking: "secret.route.checking",
  local: "secret.route.local",
  direct_encrypted: "secret.route.directEncrypted",
  pen_relay_sealed: "secret.route.penRelaySealed",
  hub_forwarded_sealed: "secret.route.hubForwardedSealed",
  hub_web_relayed: "secret.route.hubWebRelayed",
  direct_unpinned_sas: "secret.route.directUnpinnedSas",
  not_reported: "secret.route.notReported",
  hub_unsealed: "secret.route.hubUnsealed",
  unverified: "secret.route.unverified",
};

/** A hub that this page is connected to goes by the name the page knows. Only a hub further on is named by the host's reply. */
function hubName(route: SecretRouteState, connectedHost: string | null): string | undefined {
  return connectedHost ?? (route.type === "reported" ? route.trust.hubName : undefined);
}

export function SecretSystemHeader({
  actions,
  machineName,
  origin,
  access,
}: {
  readonly actions: SecretRequestActions;
  readonly machineName: string;
  readonly origin: string | null;
  readonly access: SecretAgentAccess;
}) {
  const t = useWebT();
  const { badge, route } = actions;
  const warns = badge.tone !== "neutral";
  const RouteIcon = warns ? CircleAlertIcon : LockIcon;
  return (
    <header
      data-secret-system-header=""
      data-secret-route={badge.tier}
      aria-label={t("secret.header.aria")}
      className="flex min-w-0 flex-col gap-1 border-b border-(--border-subtle) pb-2.5 text-xs text-muted-foreground"
      style={{ borderBottomWidth: "var(--hairline-width, 1px)" }}
    >
      <div className="flex min-w-0 flex-wrap items-center gap-x-1.5 gap-y-0.5">
        <span data-secret-machine="" className="min-w-0 truncate font-medium text-foreground">
          {machineName}
        </span>
        <span aria-hidden="true">·</span>
        <span data-secret-agent-access={access}>
          {t(access === "commands_can_read" ? "secret.access.commandsCanRead" : "secret.access.hiddenFromAgent")}
        </span>
      </div>
      {origin !== null ? (
        <span data-secret-origin="" className="min-w-0 break-all font-mono text-foreground">
          {origin}
        </span>
      ) : null}
      <p
        role={badge.tone === "danger" ? "alert" : "status"}
        data-secret-route-copy=""
        className={cn("flex min-w-0 items-start gap-1.5", warns && "text-foreground")}
      >
        <RouteIcon
          aria-hidden="true"
          className={cn("mt-px size-3.5 shrink-0", badge.tone === "danger" && "text-destructive")}
        />
        <span>
          {actions.originConflict
            ? t("secret.route.originConflict")
            : t(ROUTE_KEYS[badge.tier], {
                machine: machineName,
                hub: hubName(route, actions.connectedHost) ?? t("secret.route.thisHub"),
              })}
        </span>
      </p>
      {actions.routeChanged ? (
        <p role="alert" data-secret-route-changed="" className="text-destructive">
          {t("secret.route.changed")}
        </p>
      ) : null}
      {badge.canUnlock === true && actions.inputLocked ? (
        <Button type="button" size="xs" variant="secondary" className={cn(QUIET_CARD_BUTTON, "self-start")} data-secret-trust-hub="" onClick={actions.trustHub}>
          {t("secret.route.trustHub")}
        </Button>
      ) : null}
      {actions.retryRoute ? (
        <Button type="button" size="xs" variant="secondary" className={cn(QUIET_CARD_BUTTON, "self-start")} data-secret-route-retry="" onClick={actions.retryRoute}>
          {t("secret.route.retry")}
        </Button>
      ) : null}
    </header>
  );
}
