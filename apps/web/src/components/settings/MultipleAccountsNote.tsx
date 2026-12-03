import { useGT } from "gt-react";
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId, ProviderDriverKind } from "@goat/contracts";
import { InfoIcon } from "~/components/solar";

import { serverEnvironment } from "../../state/server";
import { Alert, AlertDescription } from "../ui/alert";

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
  const gt = useGT();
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
          {gt(
            "GOAT supports separate {provider} accounts. Before adding another, check which account is already signed in and keep each account's sign-in separate. Adding an account does not increase another account's usage limits.",
            { provider: guidance.name },
          )}{" "}
          <a
            href={`https://trygoat.ai/docs/user/${guidance.guide}`}
            target="_blank"
            rel="noreferrer"
          >
            {gt("Multi-account guidance")}
          </a>
        </p>
      </AlertDescription>
    </Alert>
  );
}
