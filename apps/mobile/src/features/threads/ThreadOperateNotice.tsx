import { AuthOrchestrationOperateScope, type EnvironmentId } from "@goat2/contracts";
import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { useEnvironmentScopeDenied } from "../../state/session";

export function ThreadOperateNotice({
  environmentId,
  connected,
}: {
  environmentId: EnvironmentId;
  connected: boolean;
}) {
  const gt = useSafeGT();
  const denied = useEnvironmentScopeDenied(environmentId, AuthOrchestrationOperateScope);
  return connected && denied ? (
    <Text className="pt-2 text-xs text-foreground-muted">
      {gt("This connection cannot control this task. You can still edit your draft.")}
    </Text>
  ) : null;
}
