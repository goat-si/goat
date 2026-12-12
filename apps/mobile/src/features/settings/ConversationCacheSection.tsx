import { useEffect, useState } from "react";

import { conversationCacheInBuild } from "../../connection/conversation-cache";
import { useSafeGT } from "../../i18n/safeGT";
import { part12Flags, readPart12Record, setPart12FlagOverride } from "../../perf/part12Flags";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";

const FLAG = "mobile.conversationCache";

function nextLaunchValue(): boolean {
  try {
    return readPart12Record().overrides[FLAG] === "on";
  } catch {
    return false;
  }
}

/** Writes the override for the next launch and returns what the next launch will read. */
function writeNextLaunchValue(on: boolean): boolean {
  try {
    setPart12FlagOverride(FLAG, on ? "on" : null);
  } catch {
    // The record could not be written: the switch shows what is stored.
  }
  return nextLaunchValue();
}

/**
 * The opt-in switch for mobile.conversationCache (PRD Part 12 P12-15): thread baselines in the Rust conversation cache,
 * which closes whenever the app leaves the foreground. Shown only in builds that contain the native cache, so no build
 * shows a switch that cannot work. Like every Part 12 flag it applies at the next launch, and the kill switch and the
 * crash-loop guard turn it back off.
 */
export function ConversationCacheSection() {
  const gt = useSafeGT();
  const [inBuild, setInBuild] = useState(false);
  const [next, setNext] = useState(nextLaunchValue);
  useEffect(() => {
    let mounted = true;
    void conversationCacheInBuild().then(
      (present) => {
        if (mounted) setInBuild(present);
      },
      () => undefined,
    );
    return () => {
      mounted = false;
    };
  }, []);
  if (!inBuild) return null;
  const thisLaunch = part12Flags()[FLAG] === "on";
  return (
    <SettingsSection
      title={gt("Conversation cache")}
      footer={thisLaunch ? gt("On for this launch.") : gt("Off for this launch.")}
    >
      <SettingsSwitchRow
        icon="internaldrive"
        label={gt("Native conversation cache")}
        subtitle={gt(
          "Experimental. Opens conversations from a cache on this phone that closes whenever GOAT leaves the screen. Applies the next time GOAT starts.",
        )}
        value={next}
        onValueChange={(value) => setNext(writeNextLaunchValue(value))}
      />
    </SettingsSection>
  );
}
