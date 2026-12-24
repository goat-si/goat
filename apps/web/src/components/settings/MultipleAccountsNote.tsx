import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId, ProviderDriverKind } from "@goat2/contracts";
import { InfoIcon } from "~/components/solar";

import { serverEnvironment } from "../../state/server";
import { Alert, AlertDescription } from "../ui/alert";
import "../../i18n/groups/providerSetup.ts";
import { useWebT } from "../../i18n/index.ts";

const ACCOUNT_GUIDANCE = new Map([
  ["codex", { name: "Codex", guide: "providers-codex#use-multiple-accounts" }],
  [
    "claudeAgent",
    { name: "Claude", guide: "providers-claude#separate-accounts-or-configurations" },
  ],
]);

export function MultipleAccountsNote({
  environmentId,
  driver,
}: {
  readonly environmentId: EnvironmentId;
  readonly driver: ProviderDriverKind;
}) {
  const t = useWebT();
  const providers = useAtomValue(serverEnvironment.providersValueAtom(environmentId));
  const guidance = ACCOUNT_GUIDANCE.get(driver);
  if (
    !guidance ||
    !providers?.some(
      (provider) => provider.driver === driver && provider.auth.status === "authenticated",
    )
  )
    return null;
  return (
    <Alert variant="info" role="note">
      <InfoIcon aria-hidden />
      <AlertDescription>
        <p>
          {t("providerSetup.multipleAccounts", { provider: guidance.name })}{" "}
          <a
            href={`https://trygoat.ai/docs/user/${guidance.guide}`}
            target="_blank"
            rel="noreferrer"
          >
            {t("providerSetup.multipleAccountsGuide")}
          </a>
        </p>
      </AlertDescription>
    </Alert>
  );
}
