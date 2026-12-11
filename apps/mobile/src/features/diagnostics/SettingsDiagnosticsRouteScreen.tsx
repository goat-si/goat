import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import * as Application from "expo-application";
import Constants from "expo-constants";
import * as Updates from "expo-updates";
import { useAtomValue } from "@effect/atom-react";
import * as Effect from "effect/Effect";
import { AsyncResult, Atom } from "effect/reactivity";
import { useState } from "react";
import { View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { tryCopyTextWithHaptic } from "../../lib/copyTextWithHaptic";
import { SettingsActionRow } from "../settings/components/SettingsActionRow";
import { SettingsScreen } from "../settings/components/SettingsScreen";
import { SettingsSection } from "../settings/components/SettingsSection";
import {
  formatStartupCrashReport,
  mergeCrashRecords,
  parseStartupCrashRecords,
  type StartupCrashRecord,
} from "./crash-log-model";
import { fatalErrorCrashRecords, readRecordedFatalErrors, redactCrashRecord } from "./fatal-error-log";
import { appFatalErrorLogFile } from "./fatal-error-log-file";
import { ThreadStreamsSection, useThreadStreamDiagnostics } from "./ThreadStreamsSection";
import { formatThreadStreamReport } from "@goat2/client-runtime/state/thread-stream-diagnostics";

// expo-updates retains only seven days of logs.
const LOG_WINDOW_MS = 7 * 24 * 60 * 60 * 1000;

type CrashLogState =
  | { readonly status: "loading" }
  | {
      readonly status: "ready";
      readonly records: ReadonlyArray<StartupCrashRecord>;
      /** expo-updates keeps launch crashes only in store and TestFlight builds; its log can fail to read. */
      readonly startupLog: "kept" | "disabled" | "unreadable";
      /** False when the app's own fatal error log could not be read. */
      readonly recordedLog: boolean;
    };

type StartupCrashLog =
  | { readonly status: "kept"; readonly records: ReadonlyArray<StartupCrashRecord> }
  | { readonly status: "disabled" | "unreadable" };

const startupCrashLog: Effect.Effect<StartupCrashLog> = Updates.isEnabled
  ? Effect.tryPromise(() => Updates.readLogEntriesAsync(LOG_WINDOW_MS)).pipe(
      Effect.map((entries): StartupCrashLog => ({ status: "kept", records: parseStartupCrashRecords(entries) })),
      Effect.catch((error) =>
        Effect.sync((): StartupCrashLog => {
          console.warn("[diagnostics] could not read the expo-updates log", error);
          return { status: "unreadable" };
        }),
      ),
    )
  : Effect.succeed({ status: "disabled" });

// Not kept alive: each visit to the screen re-reads both logs.
const crashLogAtom = Atom.make(
  Effect.map(
    startupCrashLog,
    (startup): CrashLogState => {
      const recorded = readRecordedFatalErrors(appFatalErrorLogFile(), Date.now());
      const startupRecords = startup.status === "kept" ? startup.records : [];
      return {
        status: "ready",
        // Redacted for the screen and the copied report, expo-updates records included.
        records: mergeCrashRecords(startupRecords, fatalErrorCrashRecords(recorded ?? [])).map(
          redactCrashRecord,
        ),
        startupLog: startup.status,
        recordedLog: recorded !== null,
      };
    },
  ),
).pipe(Atom.withLabel("mobile:diagnostics-crash-log"));

function useCrashLogState(): CrashLogState {
  const result = useAtomValue(crashLogAtom);
  return AsyncResult.isSuccess(result) ? result.value : { status: "loading" };
}

function appIdentity() {
  return {
    version: Constants.expoConfig?.version ?? "0.0.0",
    // EAS assigns build numbers remotely, so expo-constants never sees them;
    // only the installed binary knows its own.
    build: Application.nativeBuildVersion ?? "dev",
  };
}

export function SettingsDiagnosticsRouteScreen() {
  const insets = useSafeAreaInsets();
  const state = useCrashLogState();
  const [copied, setCopied] = useState(false);
  const [streamCopied, setStreamCopied] = useState(false);
  const streams = useThreadStreamDiagnostics();

  const records = state.status === "ready" ? state.records : [];
  const copyReport = async () => {
    const ok = await tryCopyTextWithHaptic(formatStartupCrashReport(records, appIdentity()), {
      target: "crash report",
    });
    if (ok) setCopied(true);
  };
  const copyStreamReport = async () => {
    const { version, build } = appIdentity();
    const report = `GOAT ${version} (${build}), copied ${new Date().toISOString()}\n\n${formatThreadStreamReport(streams)}`;
    if (await tryCopyTextWithHaptic(report, { target: "stream report" })) setStreamCopied(true);
  };

  return (
    <SettingsScreen title="Diagnostics">
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        bottomPadding={Math.max(insets.bottom, 18) + 18}
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-6 px-5 pt-4"
      >
        <SettingsSection title="Crashes">
          {state.status === "loading" ? (
            <View className="items-center gap-3 px-6 py-8">
              <AppActivityIndicator />
              <Text className="text-center text-sm text-foreground-muted">Reading crash log…</Text>
            </View>
          ) : records.length === 0 && !state.recordedLog ? (
            <EmptyState
              icon="exclamationmark.triangle"
              title="Crash log unavailable"
              detail="The app's crash log could not be read."
            />
          ) : records.length === 0 ? (
            <EmptyState
              icon="checkmark.circle"
              title="No crashes recorded"
              detail={emptyCrashLogDetail(state.startupLog)}
            />
          ) : (
            records.map((record, index) => (
              <CrashRow key={record.timestamp} record={record} first={index === 0} />
            ))
          )}
        </SettingsSection>

        <ThreadStreamsSection diagnostics={streams} />

        <View className="gap-3">
          <SettingsSection title="Actions">
            <SettingsActionRow
              icon={copied ? "checkmark" : "doc.on.doc"}
              label={copied ? "Copied" : "Copy crash report"}
              disabled={state.status !== "ready"}
              onPress={() => void copyReport()}
            />
            <SettingsActionRow
              icon={streamCopied ? "checkmark" : "doc.on.doc"}
              label={streamCopied ? "Copied" : "Copy stream report"}
              onPress={() => void copyStreamReport()}
            />
          </SettingsSection>
          <Text className="px-2 text-sm leading-normal text-foreground-muted">
            Paste the report into a GitHub issue. It contains the app version, the JavaScript error
            message, and the component stack. Error messages can quote values from the app, so read
            it over before sharing. The stream report holds only ids, counts, reply lengths and
            times, never message text, and stays on this device until you paste it.
          </Text>
        </View>
      </ScrollView>
    </SettingsScreen>
  );
}

function emptyCrashLogDetail(startupLog: "kept" | "disabled" | "unreadable"): string {
  const recorded = "No JavaScript error has closed the app in the last 7 days.";
  if (startupLog === "disabled") {
    return `${recorded} Errors during launch are kept only in store and TestFlight builds.`;
  }
  if (startupLog === "unreadable") return `${recorded} The launch crash log could not be read.`;
  return recorded;
}

function EmptyState(props: {
  readonly icon: "exclamationmark.triangle" | "checkmark.circle";
  readonly title: string;
  readonly detail: string;
}) {
  return (
    <View className="items-center gap-2 px-6 py-8">
      <SymbolView
        name={props.icon}
        size={28}
        tintColorClassName="accent-icon"
        type="monochrome"
        weight="regular"
      />
      <Text className="text-center text-base text-foreground">{props.title}</Text>
      <Text className="text-center text-sm text-foreground-muted">{props.detail}</Text>
    </View>
  );
}

function CrashRow(props: { readonly record: StartupCrashRecord; readonly first: boolean }) {
  const { record } = props;
  return (
    <View className={props.first ? "gap-1.5 p-4" : "gap-1.5 border-t border-border-subtle p-4"}>
      <Text className="text-xs text-foreground-muted">
        {new Date(record.timestamp).toLocaleString()}
      </Text>
      <Text selectable className="text-base leading-snug text-danger-foreground">
        {record.description}
      </Text>
      {record.frames.length > 0 ? (
        <Text selectable className="font-mono text-xs leading-snug text-foreground-muted">
          {record.frames.slice(0, 4).join("\n")}
        </Text>
      ) : null}
    </View>
  );
}
