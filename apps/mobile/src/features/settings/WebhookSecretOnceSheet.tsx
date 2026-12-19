import { ScrollView } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { Sheet } from "../../components/ui/Sheet";
import { useSafeGT } from "../../i18n/safeGT";
import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";

/** The signing secret exists in the caller's component state only and is discarded on close. */
export function WebhookSecretOnceSheet(props: {
  readonly secret: string;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  return (
    <Sheet title={gt("Webhook signing secret")} onClose={props.onClose}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        keyboardShouldPersistTaps="handled"
        contentContainerClassName="gap-4 p-4"
      >
        <Text className="text-sm text-foreground-muted">
          {gt("This secret will not be shown again. Copy it now.")}
        </Text>
        <Text className="text-base text-foreground" selectable>
          {props.secret}
        </Text>
        <Button
          label={gt("Copy secret")}
          onPress={() => void tryCopyTextWithHaptic(props.secret)}
          fullWidth
        />
        <Button label={gt("Done")} tone="primary" onPress={props.onClose} fullWidth />
      </ScrollView>
    </Sheet>
  );
}
