import { useEffect, useState } from "react";
import { View } from "react-native";
import { AppText } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { decodeMobilePenPairQr } from "../../connection/penRelays";
import { penPairingServices } from "../../connection/penPairingServices";
import { useSafeGT } from "../../i18n/safeGT";
import type { PenPairingDeepLink } from "./penPairingLink";

export function IncomingPenLinkCard({ link, disabled, onConfirm, onCancel }: {
  readonly link: PenPairingDeepLink;
  readonly disabled: boolean;
  readonly onConfirm: (payload: string, machine: string) => void;
  readonly onCancel: () => void;
}) {
  const gt = useSafeGT();
  const payload = link.valid ? link.payload : null;
  const [machine, setMachine] = useState<string | null | undefined>(undefined);
  // Inspect the invite locally before enabling the dial. The card is keyed to its route.
  useEffect(() => {
    let current = true;
    if (payload) {
      void penPairingServices().loadPairingRelays().then((compiledRelays) => {
        if (!current) return;
        const qr = decodeMobilePenPairQr(payload, { compiledRelays, nowSeconds: Math.floor(Date.now() / 1000) });
        qr.secret.fill(0);
        setMachine(qr.direct[0] ?? qr.nodeId);
      }).catch(() => { if (current) setMachine(null); });
    }
    return () => { current = false; };
  }, [payload]);

  const invalid = payload === null || machine === null;
  return (
    <View className="gap-3 rounded-2xl bg-card p-4">
      <AppText accessibilityRole="header" className="text-base font-goat-semibold text-foreground">
        {invalid ? gt("Invalid pairing link. Scan the QR code again.") : gt("Pair with this machine?")}
      </AppText>
      {!invalid && machine ? (
        <>
          <AppText className="text-sm text-foreground">{gt("Unverified machine · {machine}", { machine })}</AppText>
          <AppText className="text-sm text-foreground-muted">
            {gt("Continue only if you expected this invitation. Confirm the code on that machine before you approve.")}
          </AppText>
        </>
      ) : null}
      <View className="flex-row gap-2">
        {!invalid && payload && machine ? (
          <Button label={gt("Continue pairing")} tone="primary" disabled={disabled} onPress={() => onConfirm(payload, machine)} />
        ) : null}
        <Button label={gt("Cancel")} onPress={onCancel} />
      </View>
    </View>
  );
}
