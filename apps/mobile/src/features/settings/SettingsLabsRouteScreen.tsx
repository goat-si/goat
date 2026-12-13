import { useState, type ComponentProps } from "react";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import * as Dialog from "../../components/ui/Dialog";
import { AppText as Text } from "../../components/ui/AppText";
import { ListRowLayout } from "../../components/ui/ListRowLayout";
import { Notice } from "../../components/ui/Notice";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { part12Launch, type Part12FlagName } from "../../perf/part12Flags";
import { SettingsActionRow } from "./components/SettingsActionRow";
import { SettingsScreen } from "./components/SettingsScreen";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";
import { useLabsAvailability } from "./labs/labsAvailability";
import {
  LABS_INCLUDED,
  LABS_NATIVE_FEEDS,
  LABS_RUST_CLIENT,
  labsNotice,
  labsResettable,
  labsSwitchRow,
  type LabsIncludedFeature,
  type LabsNotice,
  type LabsRowStatus,
  type LabsSwitchFeature,
} from "./labs/labsFeatures";
import {
  chooseLabsFeature,
  labsLifted,
  resetLabsFeatures,
  resumeLabsFeatures,
  useLabsRecord,
} from "./labs/labsRecord";

type Icon = ComponentProps<typeof ListRowLayout>["icon"];

interface FeatureCopy {
  readonly icon: Icon;
  readonly label: string;
  readonly description: string;
}

function featureCopy(flag: Part12FlagName, gt: SafeGTFn): FeatureCopy {
  switch (flag) {
    case "mobile.feedThread":
      return {
        icon: "list.bullet",
        label: gt("Native thread feed"),
        description: gt(
          "Shows threads in the phone's own list view for smoother scrolling. Threads with content it cannot show yet keep the standard list.",
        ),
      };
    case "mobile.feedBot":
      return {
        icon: "bubble.left.and.text.bubble.right",
        label: gt("Native GOAT Bot feed"),
        description: gt(
          "Shows GOAT Bot chats in the phone's own list view. Chats with content it cannot show yet keep the standard list.",
        ),
      };
    case "mobile.clientCore":
      return {
        icon: "cpu",
        label: gt("Rust client core"),
        description: gt("Handles streaming replies in GOAT's Rust library on this phone."),
      };
    case "mobile.conversationCache":
      return {
        icon: "internaldrive",
        label: gt("Native conversation cache"),
        description: gt("Opens conversations from a cache on this phone that closes whenever GOAT leaves the screen."),
      };
  }
}

function includedFeatureCopy(feature: LabsIncludedFeature, gt: SafeGTFn): FeatureCopy {
  switch (feature) {
    case "fastWorkspaceNavigation":
      return {
        icon: "checkmark.circle",
        label: gt("Fast workspace navigation"),
        description: gt("Switching tabs keeps the screens that are already open."),
      };
    case "conversationPreparation":
      return {
        icon: "checkmark.circle",
        label: gt("Conversation preparation"),
        description: gt("Starts loading a thread or GOAT Bot chat as soon as you pick it."),
      };
    case "botStructuralTimeline":
      return {
        icon: "checkmark.circle",
        label: gt("Steady GOAT Bot timeline"),
        description: gt("A streaming reply redraws only its own message."),
      };
    case "incrementalChildIndex":
      return {
        icon: "checkmark.circle",
        label: gt("Incremental subagent lists"),
        description: gt("Subagent lists update without rescanning every thread."),
      };
  }
}

function statusLine(status: LabsRowStatus, gt: SafeGTFn): string | null {
  switch (status) {
    case "active":
      return gt("Active now.");
    case "next-on":
      return gt("Applies on next launch.");
    case "next-off":
      return gt("Turns off on next launch.");
    case "unavailable":
      return gt("Not included in this build.");
    case "off":
    case "checking":
      return null;
  }
}

/**
 * Settings -> Labs: the Part 12 features a person can switch (perf/part12Flags.ts), on by default since Cut R4. A choice
 * applies at the next launch, so each row says whether the feature runs now and what the next launch does. Features this
 * build cannot run show no switch; features already on for everyone are listed without one. The crash-loop guard's kill
 * shows a notice with Turn back on, and Reset all puts every flag back on its default.
 */
export function SettingsLabsRouteScreen() {
  const gt = useSafeGT();
  const insets = useSafeAreaInsets();
  const launch = part12Launch();
  const record = useLabsRecord();
  const availability = useLabsAvailability();
  const [saveFailed, setSaveFailed] = useState(false);
  const notice = labsNotice({ launchSource: launch.source, record, lifted: labsLifted() });
  const saved = (written: boolean) => setSaveFailed(!written);

  const confirmReset = () => {
    Dialog.confirm({
      title: gt("Reset all Labs features?"),
      message: gt("Every Labs feature goes back to its default the next time GOAT starts."),
      cancelText: gt("Cancel"),
      confirmText: gt("Reset"),
      destructive: true,
      onConfirm: () => saved(resetLabsFeatures()),
    });
  };

  const switchRows = (features: ReadonlyArray<LabsSwitchFeature>) =>
    features.map((feature) => (
      <LabsSwitch
        key={feature.flag}
        feature={feature}
        onChoose={(on) => saved(chooseLabsFeature(feature.flag, on))}
        row={labsSwitchRow({ feature, launchFlags: launch.flags, launchSource: launch.source, record, availability })}
      />
    ));

  return (
    <SettingsScreen title={gt("Labs")}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        bottomPadding={Math.max(insets.bottom, 18) + 18}
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-6 px-5 pt-4"
      >
        <Text className="px-2 text-sm leading-normal text-foreground-muted">
          {gt("Try features that are still being tested. A change applies the next time GOAT starts.")}
        </Text>
        <LabsNoticeSection notice={notice} onResume={() => saved(resumeLabsFeatures())} />
        {saveFailed ? <Notice tone="danger" message={gt("Labs settings could not be saved. Try again.")} /> : null}
        <SettingsSection title={gt("Native feeds")}>{switchRows(LABS_NATIVE_FEEDS)}</SettingsSection>
        <SettingsSection title={gt("Rust client")}>{switchRows(LABS_RUST_CLIENT)}</SettingsSection>
        <SettingsSection
          title={gt("Included for everyone")}
          footer={gt("These improvements are on for everyone in this version, so they have no switch.")}
        >
          {LABS_INCLUDED.map((feature) => {
            const copy = includedFeatureCopy(feature, gt);
            return <ListRowLayout key={feature} icon={copy.icon} label={copy.label} description={copy.description} />;
          })}
        </SettingsSection>
        <SettingsSection
          footer={gt(
            "If GOAT closes unexpectedly twice in a row with a Labs feature on, it turns them all off at the next start.",
          )}
        >
          <SettingsActionRow
            icon="arrow.counterclockwise"
            label={gt("Reset all Labs features")}
            tone="danger"
            disabled={!labsResettable(record)}
            onPress={confirmReset}
          />
        </SettingsSection>
      </ScrollView>
    </SettingsScreen>
  );
}

function LabsSwitch(props: {
  readonly feature: LabsSwitchFeature;
  readonly row: ReturnType<typeof labsSwitchRow>;
  readonly onChoose: (on: boolean) => void;
}) {
  const gt = useSafeGT();
  const copy = featureCopy(props.feature.flag, gt);
  const status = statusLine(props.row.status, gt);
  const description = status === null ? copy.description : copy.description + "\n" + status;
  if (!props.row.switchable) {
    // Nothing to switch in this build (or the build is still being asked): no switch, never a broken one.
    return <ListRowLayout icon={copy.icon} label={copy.label} description={description} disabled />;
  }
  return (
    <SettingsSwitchRow
      icon={copy.icon}
      label={copy.label}
      subtitle={description}
      value={props.row.chosen}
      disabled={!props.row.editable}
      onValueChange={props.onChoose}
    />
  );
}

function LabsNoticeSection(props: { readonly notice: LabsNotice; readonly onResume: () => void }) {
  const gt = useSafeGT();
  switch (props.notice) {
    case "crash-loop":
      return (
        <SettingsSection
          title={gt("Labs features were turned off")}
          footer={gt(
            "GOAT closed unexpectedly twice in a row with Labs features on, so it started with all of them off. Your choices are kept: turn them back on once an update fixes the problem, or reset them.",
          )}
        >
          <SettingsActionRow icon="arrow.clockwise" label={gt("Turn back on")} onPress={props.onResume} />
        </SettingsSection>
      );
    case "paused":
      return (
        <SettingsSection
          title={gt("Labs features are paused")}
          footer={gt("Every Labs feature stays off until you turn them back on.")}
        >
          <SettingsActionRow icon="arrow.clockwise" label={gt("Turn back on")} onPress={props.onResume} />
        </SettingsSection>
      );
    case "resumed":
      return (
        <Notice icon="checkmark.circle" message={gt("Labs features turn back on the next time GOAT starts.")} />
      );
    case "storage-read":
      return (
        <Notice
          icon="exclamationmark.triangle"
          message={gt("Labs settings could not be read on this phone. Try again after restarting GOAT.")}
        />
      );
    case "storage-launch":
      return (
        <Notice
          icon="exclamationmark.triangle"
          message={gt("GOAT could not update its Labs settings when it started, so Labs features are off until the next start.")}
        />
      );
    case null:
      return null;
  }
}
