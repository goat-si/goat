import { useEffect, useState } from "react";

import { conversationCacheInBuild } from "../../connection/conversation-cache";
import { useSafeGT } from "../../i18n/safeGT";
import { part12DefaultFlagValue, part12Launch, part12RecordFlags } from "../../perf/part12Flags";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";
import { labsChoicesEditable } from "./labs/labsFeatures";
import { chooseLabsFeature, useLabsRecord } from "./labs/labsRecord";

const FLAG = "mobile.conversationCache";

/**
 * The switch for mobile.conversationCache (PRD Part 12 P12-15, on by default since Cut R4): thread baselines in the Rust
 * conversation cache, which closes whenever the app leaves the foreground. Shown only in builds that contain the native
 * cache, so no build shows a switch that cannot work. Like every Part 12 flag it applies at the next launch, and the kill
 * switch and the crash-loop guard turn it back off. It reads and writes the record through labsRecord, so it always
 * agrees with the same switch on Settings -> Labs (a write that fails leaves the switch on what is stored), and like Labs
 * it is locked while a kill holds the flags off.
 */
export function ConversationCacheSection() {
  const gt = useSafeGT();
  const [inBuild, setInBuild] = useState(false);
  const record = useLabsRecord();
  const next = (record === null ? part12DefaultFlagValue(FLAG) : part12RecordFlags(record)[FLAG]) === "on";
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
  const launch = part12Launch();
  const thisLaunch = launch.flags[FLAG] === "on";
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
        disabled={!labsChoicesEditable(record, launch.source)}
        onValueChange={(value) => void chooseLabsFeature(FLAG, value)}
      />
    </SettingsSection>
  );
}
