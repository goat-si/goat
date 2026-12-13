// The Pool's failover notice in the main bot's chat (W2-Pool Step 3, host_status.poolBrain.failover), the phone's copy of
// apps/web/src/bot-home/PoolFailoverBanner.tsx: the primary computer is asleep or offline, and another desktop answers for
// the main bot meanwhile (or none can, and messages wait). Dismiss hides this failover on this phone; the next one (a new
// brain lease) shows again. Nothing is drawn with the Pool off, while no failover is on, or before the kept dismissals load.
import type { EnvironmentId } from "@goat2/contracts";
import { poolMachineName, visibleFailover } from "@goat2/client/pool-brain";
import { Pressable, View } from "react-native";

import { AppText } from "../../../components/ui/AppText";
import { SymbolView } from "../../../components/ui/AppSymbol";
import { useSafeGT } from "../../../i18n/safeGT";
import { dismissPoolFailover, useDismissedPoolFailovers } from "./mobilePoolDismissed";
import { useMobilePoolBrain, useMobilePoolMachines } from "./mobilePoolState";

export function useHasVisiblePoolFailover(environmentId: EnvironmentId | null): boolean {
  const brain = useMobilePoolBrain(environmentId);
  const dismissed = useDismissedPoolFailovers();
  return dismissed !== null && visibleFailover(brain, dismissed) !== null;
}

export function PoolFailoverBanner({ environmentId }: { readonly environmentId: EnvironmentId | null }) {
  const brain = useMobilePoolBrain(environmentId);
  const machines = useMobilePoolMachines(environmentId);
  const dismissed = useDismissedPoolFailovers();
  const gt = useSafeGT();
  const notice = dismissed === null ? null : visibleFailover(brain, dismissed);
  if (!notice) return null;
  const sleeping = poolMachineName(machines, notice.sleepingMachine);
  const message = notice.answeredBy
    ? gt("{sleeping} is asleep or offline. {answering} answers for the main bot meanwhile.", {
        sleeping,
        answering: poolMachineName(machines, notice.answeredBy),
      })
    : gt("{sleeping} is asleep or offline, and no computer that can answer for the main bot is online. Messages wait until it is back.", { sleeping });
  return (
    <View accessibilityLiveRegion="polite" className="flex-row items-center gap-3 px-4 py-1">
      <SymbolView name="moon" size={16} tintColorClassName="accent-icon-muted" type="monochrome" weight="regular" />
      <AppText textRole="footnote" className="min-w-0 flex-1 text-foreground-muted">
        {message}
      </AppText>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={gt("Dismiss this notice")}
        onPress={() => dismissPoolFailover(notice.id)}
        className="min-h-[44px] min-w-[44px] items-center justify-center px-2 active:opacity-70 android:min-h-[48px] android:min-w-[48px]"
      >
        <AppText textRole="footnote" className="font-goat-medium text-foreground">
          {gt("Dismiss")}
        </AppText>
      </Pressable>
    </View>
  );
}
