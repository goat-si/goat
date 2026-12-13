import { useSafeGT } from "../../i18n/safeGT";
import { RegistryContext, useAtomSet, useAtomValue } from "@effect/atom-react";
import { goatBotAlertChoices } from "@goat2/client-runtime/goatBot";
import type { BotProfile, EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { useContext, useLayoutEffect, useRef, useState } from "react";
import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";

import { ScreenScrollView } from "../../components/ui/ScreenScrollView";
import { channelEnvironment } from "../../state/channels";
import { useEnvironments } from "../../state/environments";
import { environmentPresentations } from "../../state/presentation";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";
import { useEnvironmentQuery } from "../../state/query";
import { MobileBotProfileSheet } from "../goat-bot/MobileBotProfileSheet";
import { useMobileBotAvatarActions } from "../goat-bot/useMobileBotAvatarActions";
import { useMobileGoatBotColorEditable } from "../goat-bot/useMobileGoatBotMemberModel";
import {
  isComputerReadable,
  useComputerReadable,
  useComputerStartingOver,
  useKeptPerComputer,
} from "../goat-bot/useKeptPerComputer";
import { useMobileBotManage } from "../goat-bot/useMobileBotManage";
import { pickMobileGoatBotEnvironment } from "../goat-bot/goatBotHomeMode";
import { useMobileGoatBotHomeSettings } from "../goat-bot/useMobileGoatBotHomeSettings";
import { useMobileGoatBotModel } from "../goat-bot/useMobileGoatBotModel";
import { MobileBackupModelsSection } from "./MobileBackupModelsSection";
import { MobileProactiveBotSection } from "./MobileProactiveBotSection";
import { SettingsChoiceRow } from "./components/SettingsChoiceRow";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";
import { SettingsRow } from "./components/SettingsRow";
import { SettingsScreen } from "./components/SettingsScreen";
import { SettingsSection } from "./components/SettingsSection";
import {
  clearMobileSession,
  confirmResetMobileBotMemory,
  resetMobileBotMemory,
} from "../../lib/goat2SessionActions";
function resolveProactiveTarget(
  home: Pick<
    ReturnType<typeof useMobileGoatBotHomeSettings>,
    "supported" | "resolution" | "environments" | "botRef" | "pickedEnvironmentId"
  >,
): { environmentId: EnvironmentId; connected: boolean } | null {
  if (home.supported) {
    if (home.resolution.state === "claimed" && home.resolution.homeKnown) {
      return {
        environmentId: home.resolution.claim.environmentId,
        connected: home.resolution.homeConnected,
      };
    }
    return null;
  }
  let fallbackEnv = pickMobileGoatBotEnvironment(
    home.environments,
    home.botRef ?? null,
    home.pickedEnvironmentId ?? null,
  );
  if (!fallbackEnv) {
    fallbackEnv = home.environments.find((entry) => entry.connected) ?? null;
  }
  if (!fallbackEnv) {
    fallbackEnv = home.environments[0] ?? null;
  }
  if (!fallbackEnv) {
    return null;
  }
  return {
    environmentId: fallbackEnv.environmentId,
    connected: fallbackEnv.connected,
  };
}

/** The home belongs to the cluster, independent of the Settings environment filter. */
export function SettingsGoatBotRouteScreen() {
  const gt = useSafeGT();
  const {
    supported,
    resolution,
    targets,
    environments,
    writableIds,
    busy,
    error,
    changeHome,
    botRef,
    pickedEnvironmentId,
  } = useMobileGoatBotHomeSettings();
  const claim = resolution.state === "claimed" ? resolution.claim : null;
  const proactiveTarget = resolveProactiveTarget({
    supported,
    resolution,
    environments,
    botRef,
    pickedEnvironmentId,
  });
  const label = (environmentId: EnvironmentId) =>
    environments.find((entry) => entry.environmentId === environmentId)?.label ?? gt("Saved machine");
  const status =
    resolution.state === "unknown"
      ? gt("Loading…")
      : claim === null
        ? gt("Not chosen yet")
        : resolution.state === "claimed" && !resolution.homeKnown
          ? gt("Not connected ({id})", { id: claim.environmentId.slice(0, 8) })
          : resolution.state === "claimed" && !resolution.homeConnected
            ? gt("Waiting for {computer}", { computer: label(claim.environmentId) })
            : label(claim.environmentId);
  return (
    <SettingsScreen title={gt("GOAT Bot")}>
      <ScreenScrollView
        contentInsetAdjustmentBehavior="automatic"
        contentContainerClassName="gap-4 px-5 pt-4 pb-8"
      >
        {!supported ? (
          <Text className="text-foreground-muted">
            {environments.length === 0
              ? gt("Pair a machine to choose where GOAT Bot runs.")
              : gt("Update GOAT on your computer to choose where GOAT Bot runs.")}
          </Text>
        ) : (
          <>
            {resolution.state === "claimed" && resolution.homeKnown ? (
              <GoatBotProfileSection
                key={"profile:" + resolution.claim.environmentId}
                environmentId={resolution.claim.environmentId}
                connected={resolution.homeConnected}
              />
            ) : null}
            <Text className="text-foreground-muted">
              {gt("The computer where GOAT Bot answers and receives work.")}
            </Text>
            <Text accessibilityLiveRegion="polite" className="text-foreground">
              {busy ? gt("Saving…") : status}
            </Text>
            {error ? (
              <Text accessibilityRole="alert" className="text-danger-foreground">
                {error}
              </Text>
            ) : null}
            <MobileBotAlertSettings writableIds={writableIds} />
            <SettingsSection title={gt("Computers")}>
              {targets
                .filter((target) => target.supportsHome && target.supportsBot)
                .map((target) => (
                  <SettingsRow
                    key={target.environmentId}
                    icon="desktopcomputer"
                    label={label(target.environmentId)}
                    value={
                      target.environmentId === claim?.environmentId
                        ? gt("Current home")
                        : !target.connected
                          ? gt("Offline")
                          : !writableIds.has(target.environmentId)
                            ? gt("Permission required")
                            : undefined
                    }
                    disabled={
                      busy ||
                      resolution.state === "unknown" ||
                      !target.connected ||
                      !writableIds.has(target.environmentId)
                    }
                    onPress={() => changeHome(target.environmentId)}
                  />
                ))}
            </SettingsSection>
            {resolution.state === "claimed" && resolution.homeKnown ? (
              <GoatBotModelSection
                key={resolution.claim.environmentId}
                environmentId={resolution.claim.environmentId}
                computer={label(resolution.claim.environmentId)}
                connected={resolution.homeConnected}
                canWrite={writableIds.has(resolution.claim.environmentId)}
              />
            ) : null}
          </>
        )}
        {proactiveTarget !== null ? (
          <MobileProactiveBotSection
            key={"proactive:" + proactiveTarget.environmentId}
            environmentId={proactiveTarget.environmentId}
            computer={label(proactiveTarget.environmentId)}
            connected={proactiveTarget.connected}
            canWrite={writableIds.has(proactiveTarget.environmentId)}
          />
        ) : null}
        <GoatBotThreadsVisibilitySection />
      </ScreenScrollView>
    </SettingsScreen>
  );
}

/**
 * The device-local "Show GOAT Bot threads" switch, the same preference Thread behavior › Thread
 * list switches and the thread list reads. Off by default; it needs no computer, so it shows even
 * when none can run GOAT Bot.
 */
function GoatBotThreadsVisibilitySection() {
  const gt = useSafeGT();
  const preferences = useAtomValue(mobilePreferencesAtom);
  const savePreferences = useAtomSet(updateMobilePreferencesAtom);
  return (
    <SettingsSection title={gt("Visibility")}>
      <SettingsSwitchRow
        icon="bubble.left.and.bubble.right"
        label={gt("Show GOAT Bot threads")}
        subtitle={gt(
          "List bot conversations and the work bots keep under their tasks. Search finds them either way. Applies to this device.",
        )}
        value={AsyncResult.isSuccess(preferences) && preferences.value.showGoatBotThreads === true}
        onValueChange={(value) => savePreferences({ showGoatBotThreads: value })}
      />
    </SettingsSection>
  );
}

function MobileBotAlertSettings({
  writableIds,
}: {
  readonly writableIds: ReadonlySet<EnvironmentId>;
}) {
  const { presentationById } = useEnvironments();
  return [...presentationById].flatMap(([environmentId, computer]) =>
    computer.connection.phase === "connected" &&
    computer.serverConfig?.environment.capabilities.goatBotAttention === true
      ? [
          <MobileBotAlertSettingsRows
            key={environmentId}
            environmentId={environmentId}
            label={computer.entry.target.label}
            canWrite={writableIds.has(environmentId)}
          />,
        ]
      : [],
  );
}

function MobileBotAlertSettingsRows({
  environmentId,
  label,
  canWrite,
}: {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly canWrite: boolean;
}) {
  const gt = useSafeGT();
  const model = useMobileGoatBotModel(environmentId, canWrite);
  if (!model) return null;
  return (
    <SettingsSection title={gt("Bot alerts on {label}", { label })}>
      {goatBotAlertChoices.map(({ value, label: choice }) => (
        <SettingsChoiceRow
          key={value}
          label={choice}
          selected={model.settings.goatBotAlerts === value}
          disabled={!model.allowed}
          onPress={() => void model.save({ goatBotAlerts: value })}
        />
      ))}
      {model.error ? <Text accessibilityRole="alert">{model.error}</Text> : null}
    </SettingsSection>
  );
}

async function runMemberLifecycleAction(action: () => Promise<unknown>, finish: () => void) {
  try {
    await action();
  } finally {
    finish();
  }
}

/**
 * The main bot's name, avatar and purpose on its home computer. Offline it shows what the roster
 * last read there and stays closed; refused or removed, it shows nothing from that computer.
 */
function GoatBotProfileSection({
  environmentId,
  connected,
}: {
  readonly environmentId: EnvironmentId;
  readonly connected: boolean;
}) {
  const gt = useSafeGT();
  const registry = useContext(RegistryContext);
  const { presentationById } = useEnvironments();
  const capabilities = presentationById.get(environmentId)?.serverConfig?.environment.capabilities;
  const supported = capabilities?.goatBotProfileEdit === true;
  // The roster's exact read, so both share one request and one kept answer.
  const profiles = useEnvironmentQuery(
    supported && connected
      ? channelEnvironment.listBots({
          environmentId,
          input: capabilities?.goatBotMembers === true ? { includeDeleted: true } : {},
        })
      : null,
  );
  const listed = useKeptPerComputer("bots", environmentId, profiles, !connected);
  const readable = useComputerReadable(environmentId);
  const startingOver = useComputerStartingOver(environmentId);
  const mayEdit = useAtomValue(channelEnvironment.updateBot.permissionAtom(environmentId));
  const main = listed?.bots.find((bot) => bot.role === "main");
  const members =
    capabilities?.goatBotMembers === true && readable
      ? (listed?.bots.filter((bot) => bot.role !== "main") ?? [])
      : [];
  const activeMembers = members.filter((bot) => bot.state !== "deleted");
  const archivedMembers = members.filter((bot) => bot.state === "deleted");
  // Memory isolation is offered for the bots that still answer: the main bot and active members.
  const isolatable =
    capabilities?.goatBotMemoryIsolation === true && readable
      ? [...(main === undefined ? [] : [main]), ...activeMembers]
      : [];
  const manage = useMobileBotManage(environmentId, main?.name);
  const colorEditable = useMobileGoatBotColorEditable(environmentId);
  const avatarActions = useMobileBotAvatarActions(environmentId);
  // The sheet holds the bot's profile, so a list read again on reconnect keeps it open; it closes
  // for good once this computer may not be read.
  const [editing, setEditing] = useState<BotProfile | null>(null);
  const [busyBotId, setBusyBotId] = useState<string | null>(null);
  const [archivedOpen, setArchivedOpen] = useState(false);
  if (editing !== null && !readable) setEditing(null);
  if (!supported) return null;
  // Starting over, a refusal being asked again is still loading; one that stands is not.
  const loadFailed = startingOver
    ? profiles.error !== null && !profiles.isPending
    : !readable || profiles.error !== null;
  const runMemberLifecycle = (bot: BotProfile, action: "archive" | "restore") => {
    if (!isComputerReadable(registry, environmentId)) return;
    setBusyBotId(bot.botId);
    return runMemberLifecycleAction(
      () => (action === "restore" ? manage.restore(bot) : manage.remove(bot)),
      () => setBusyBotId((current) => (current === bot.botId ? null : current)),
    );
  };
  const onPressArchive = (bot: BotProfile) => {
    Dialog.alert(
      gt("Archive {name}?", { name: bot.name }),
      gt("It stops answering. Its conversation is kept and you can restore it from Archived."),
      [
        { text: gt("Cancel"), style: "cancel" },
        {
          text: gt("Archive"),
          style: "destructive",
          onPress: () => {
            void runMemberLifecycle(bot, "archive");
          },
        },
      ],
    );
  };
  const memberValue = (bot: BotProfile, idle: string) =>
    busyBotId === bot.botId
      ? bot.state === "deleted"
        ? gt("Restoring…")
        : gt("Archiving…")
      : !connected
        ? gt("Offline")
        : !manage.mayManage
          ? gt("Permission required")
          : idle;
  return (
    <>
      <SettingsSection title={gt("Profile")}>
        <SettingsRow
          icon="person.crop.circle"
          label={main === undefined ? "GOAT Bot" : [main.avatar, main.name].filter(Boolean).join(" ")}
          value={
            loadFailed
              ? gt("Couldn't load")
              : !connected
                ? gt("Offline")
                : main === undefined
                  ? listed == null
                    ? gt("Loading…")
                    : gt("Not started yet")
                  : mayEdit
                    ? gt("Edit")
                    : gt("Permission required")
          }
          disabled={main === undefined || !manage.canEdit}
          onPress={() => setEditing(main ?? null)}
        />
        {main?.purpose ? (
          <Text className="px-4 py-2 text-foreground-muted">{main.purpose}</Text>
        ) : null}
        {editing !== null ? (
          <MobileBotProfileSheet
            mode="edit"
            isMainBot={editing.role === "main"}
            initial={editing}
            colorEditable={colorEditable}
            avatarActions={avatarActions}
            tools={capabilities?.goatBotTools === true ? (editing.tools ?? null) : undefined}
            instructionsEditable={capabilities?.goatBotInstructions === true}
            canSubmit={manage.canEdit}
            unavailableReason={manage.connected ? undefined : manage.offlineReason}
            onClose={() => setEditing(null)}
            // Save reads the store when pressed: a refusal not yet rendered sends nothing.
            onSubmit={(changes) =>
              isComputerReadable(registry, environmentId)
                ? manage.update(editing, changes)
                : Promise.resolve(null)
            }
          />
        ) : null}
      </SettingsSection>
      {isolatable.length > 0 ? (
        <BotMemoryIsolationSection
          bots={isolatable}
          read={profiles.successResult}
          connected={connected}
          mayEdit={mayEdit}
          canEdit={manage.canEdit}
          // Read when pressed: a refusal not yet rendered sends nothing.
          onChange={(bot, excluded) =>
            isComputerReadable(registry, environmentId)
              ? manage.setMemoryIsolation(bot, excluded)
              : Promise.resolve(null)
          }
        />
      ) : null}
      {readable && (main !== undefined || activeMembers.length > 0) ? (
        <BotResetSection
          environmentId={environmentId}
          bots={[...(main === undefined ? [] : [main]), ...activeMembers]}
          connected={connected}
        />
      ) : null}
      {activeMembers.length > 0 ? (
        <SettingsSection title={gt("Member bots")}>
          {activeMembers.map((bot) => (
            <SettingsRow
              key={bot.botId}
              icon="archivebox"
              label={botLabel(bot)}
              value={memberValue(bot, gt("Archive"))}
              disabled={busyBotId !== null || !manage.canManage}
              onPress={() => onPressArchive(bot)}
            />
          ))}
        </SettingsSection>
      ) : null}
      {archivedMembers.length > 0 ? (
        // Folded by default so bots that no longer answer stay out of the way.
        <SettingsSection title={gt("Archived bots")}>
          <SettingsRow
            icon={archivedOpen ? "chevron.down" : "chevron.right"}
            label={gt("Archived ({count})", { count: archivedMembers.length })}
            value={archivedOpen ? gt("Hide") : gt("Show")}
            onPress={() => setArchivedOpen((open) => !open)}
          />
          {archivedOpen ? (
            <>
              {archivedMembers.map((bot) => (
                <SettingsRow
                  key={bot.botId}
                  icon="arrow.uturn.backward"
                  label={botLabel(bot)}
                  value={memberValue(bot, gt("Restore"))}
                  disabled={busyBotId !== null || !manage.canManage}
                  onPress={() => void runMemberLifecycle(bot, "restore")}
                />
              ))}
              <Text className="px-4 py-2 text-foreground-muted">
                {gt(
                  "Archived bots keep their conversation until restored or permanently deleted. To delete a bot permanently, use GOAT on its host computer.",
                )}
              </Text>
            </>
          ) : null}
        </SettingsSection>
      ) : null}
    </>
  );
}

function botLabel(bot: BotProfile) {
  return [bot.avatar, bot.name].filter(Boolean).join(" ");
}

function BotResetSection({
  environmentId,
  bots,
  connected,
}: {
  readonly environmentId: EnvironmentId;
  readonly bots: ReadonlyArray<BotProfile>;
  readonly connected: boolean;
}) {
  const gt = useSafeGT();
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<{ readonly kind: "ok" | "error"; readonly text: string } | null>(null);
  const single = bots.length === 1;

  const runSessionReset = async (bot: BotProfile) => {
    const key = `session:${bot.botId}`;
    setBusyKey(key);
    setFeedback(null);
    const res = await clearMobileSession({
      environmentId,
      threadId: String(bot.sessionThreadId),
      reason: "bot_session_reset",
    });
    setBusyKey(null);
    setFeedback(
      res.ok
        ? { kind: "ok", text: gt("Session reset. The next message starts a fresh context.") }
        : { kind: "error", text: res.message },
    );
  };

  const runMemoryReset = (bot: BotProfile) => {
    confirmResetMobileBotMemory(gt, {
      botName: bot.name,
      onConfirm: () => {
        const key = `memory:${bot.botId}`;
        setBusyKey(key);
        setFeedback(null);
        void resetMobileBotMemory({ environmentId, botId: String(bot.botId) }).then((res) => {
          setBusyKey(null);
          setFeedback(
            res.ok
              ? { kind: "ok", text: gt("Bot memory reset. Active sessions will start fresh without prior memory.") }
              : { kind: "error", text: res.message },
          );
        });
      },
    });
  };

  return (
    <SettingsSection title={gt("Session and memory")}>
      {bots.map((bot) => (
        <SettingsRow
          key={`reset-session:${bot.botId}`}
          icon="arrow.clockwise"
          label={single ? gt("Reset session") : gt("Reset {name}'s session", { name: bot.name })}
          value={
            busyKey === `session:${bot.botId}`
              ? gt("Resetting…")
              : !connected
                ? gt("Offline")
                : undefined
          }
          disabled={!connected || busyKey !== null}
          onPress={() => void runSessionReset(bot)}
        />
      ))}
      {bots.map((bot) => (
        <SettingsRow
          key={`reset-memory:${bot.botId}`}
          icon="trash"
          label={single ? gt("Reset bot memory") : gt("Reset {name}'s memory", { name: bot.name })}
          value={
            busyKey === `memory:${bot.botId}`
              ? gt("Resetting…")
              : !connected
                ? gt("Offline")
                : undefined
          }
          disabled={!connected || busyKey !== null}
          onPress={() => runMemoryReset(bot)}
        />
      ))}
      {feedback ? (
        <Text
          accessibilityRole={feedback.kind === "error" ? "alert" : "text"}
          className={feedback.kind === "error" ? "px-4 py-2 text-danger-foreground" : "px-4 py-2 text-foreground-muted"}
        >
          {feedback.text}
        </Text>
      ) : null}
    </SettingsSection>
  );
}

/**
 * One switch per bot that answers: on, the bot reads neither USER.md nor the shared MEMORY.md and
 * keeps to its own memory. Offline or without permission the switches keep the last value read and
 * stay off, saying why; a failed save puts the switch back and says what went wrong. A saved value
 * shows until the bot list next answers after the save, and from then on the list decides, so a
 * change another device made meanwhile is not hidden.
 */
function BotMemoryIsolationSection({
  bots,
  read,
  connected,
  mayEdit,
  canEdit,
  onChange,
}: {
  readonly bots: ReadonlyArray<BotProfile>;
  /** The bot list's latest settled answer; null while one is on its way. */
  readonly read: object | null;
  readonly connected: boolean;
  readonly mayEdit: boolean;
  readonly canEdit: boolean;
  readonly onChange: (bot: BotProfile, excluded: boolean) => Promise<string | null>;
}) {
  const gt = useSafeGT();
  const [saving, setSaving] = useState<{ readonly botId: string; readonly value: boolean } | null>(
    null,
  );
  // Saved values with the answer they were saved over; dropped once the list agrees or answers again.
  const [saved, setSaved] = useState<
    ReadonlyMap<string, { readonly value: boolean; readonly over: object | null }>
  >(new Map());
  const [error, setError] = useState<string | null>(null);
  // The latest answer, for a save that finishes after the render it started in.
  const latestRead = useRef(read);
  useLayoutEffect(() => {
    latestRead.current = read;
  });
  const stale = [...saved].filter(
    ([botId, { value, over }]) =>
      (read !== null && read !== over) ||
      bots.some((bot) => bot.botId === botId && (bot.excludeSharedMemory === true) === value),
  );
  if (stale.length > 0)
    setSaved((current) => {
      const next = new Map(current);
      for (const [botId] of stale) next.delete(botId);
      return next;
    });
  const valueOf = (bot: BotProfile) =>
    saving?.botId === bot.botId
      ? saving.value
      : (saved.get(bot.botId)?.value ?? bot.excludeSharedMemory === true);
  const change = async (bot: BotProfile, value: boolean) => {
    setSaving({ botId: bot.botId, value });
    setError(null);
    const failure = await onChange(bot, value);
    // The answer shown when the save finished: one that landed while it was on its way may have been
    // asked before it, so only a later one carries the bot's word on the save.
    const over = latestRead.current;
    if (failure === null) setSaved((current) => new Map(current).set(bot.botId, { value, over }));
    else setError(failure);
    setSaving(null);
  };
  return (
    <>
      <SettingsSection title={gt("Memory")}>
        {bots.map((bot) => (
          <SettingsSwitchRow
            key={bot.botId}
            label={gt("Keep {name}'s memory separate", { name: bot.name })}
            subtitle={gt(
              "It won't read USER.md or the shared MEMORY.md. Takes effect with its next message.",
            )}
            value={valueOf(bot)}
            disabled={!canEdit || saving !== null}
            onValueChange={(value) => void change(bot, value)}
          />
        ))}
      </SettingsSection>
      {!connected ? (
        <Text className="text-foreground-muted">
          {gt("Changing memory needs the computer connected.")}
        </Text>
      ) : !mayEdit ? (
        <Text className="text-foreground-muted">
          {gt("This device doesn't have permission to change bot memory.")}
        </Text>
      ) : null}
      {error ? (
        <Text accessibilityRole="alert" className="text-danger-foreground">
          {error}
        </Text>
      ) : null}
    </>
  );
}

/**
 * Messages, Workers and Model on the home computer, shown only while this phone may read it, the
 * same check as Profile, connected or not. Offline they keep the config last loaded from it and
 * stay closed to changes; refused or removed, they show none of it, and while a fresh bot list is
 * asked after that they read as loading.
 */
function GoatBotModelSection({
  environmentId,
  computer,
  connected,
  canWrite,
}: {
  readonly environmentId: EnvironmentId;
  readonly computer: string;
  readonly connected: boolean;
  readonly canWrite: boolean;
}) {
  const gt = useSafeGT();
  const registry = useContext(RegistryContext);
  const readable = useComputerReadable(environmentId);
  const startingOver = useComputerStartingOver(environmentId);
  const { presentationById } = useEnvironments();
  const capabilities = presentationById.get(environmentId)?.serverConfig?.environment.capabilities;
  // The roster's read; shared with Profile so both reuse one request and the main bot's model stays current.
  const list = useEnvironmentQuery(
    connected &&
      capabilities?.goatBotProfiles === true &&
      (startingOver || capabilities.goatBotMemberModelEdit === true)
      ? channelEnvironment.listBots({
          environmentId,
          input: capabilities.goatBotMembers === true ? { includeDeleted: true } : {},
        })
      : null,
  );
  const mainBot = list.data?.bots.find((bot) => bot.role === "main") ?? null;
  const model = useMobileGoatBotModel(environmentId, canWrite, mainBot);
  const [pickerOpen, setPickerOpen] = useState(false);
  if (pickerOpen && !(connected && readable)) setPickerOpen(false);
  if (!readable || !model) {
    // Connected, the config is still loading.
    if (readable && connected) return null;
    const pending = readable || (startingOver && !(list.error !== null && !list.isPending));
    return (
      <>
        <Text className="text-foreground-muted">
          {!pending
            ? gt("Couldn't load these settings from {computer}.", { computer })
            : connected
              ? gt("Loading…")
              : gt("Shown when {computer} connects.", { computer })}
        </Text>
        {[gt("Messages"), gt("Workers"), gt("Model")].map((title) => (
          <SettingsSection key={title} title={title}>
            {null}
          </SettingsSection>
        ))}
      </>
    );
  }
  const { state: modelState, settings, saving, error } = model;
  const allowed = model.allowed && connected;
  const modelAllowed = (model.modelAllowed ?? model.allowed) && connected;
  // Read when pressed: a refusal or a drop not yet rendered saves nothing.
  const save = (patch: Parameters<typeof model.save>[0]) => {
    const live = registry.get(environmentPresentations.presentationsAtom).get(environmentId);
    if (live?.connection.phase === "connected" && isComputerReadable(registry, environmentId))
      void model.save(patch);
  };

  return (
    <>
      {connected ? null : (
        <Text className="text-foreground-muted">
          {gt("Last read from {computer}, so these may be out of date. Changes need it connected.", {
            computer,
          })}
        </Text>
      )}
      <SettingsSection title={gt("Messages")}>
        <SettingsSwitchRow
          label={gt("Answer with the bot session")}
          subtitle={gt(
            "Use the bot session to understand and answer messages. Turn off to use reception first.",
          )}
          value={settings.goatBotSessionRouting === "session"}
          disabled={!allowed}
          onValueChange={(value) =>
            save({ goatBotSessionRouting: value ? "session" : "reception" })
          }
        />
      </SettingsSection>
      <SettingsSection title={gt("Workers")}>
        <SettingsSwitchRow
          label={gt("Automatically choose a worker computer")}
          subtitle={gt(
            "Use connected SSH computers with the same repository and model, based on quota and active work. Instructions, notes and named skills go to the selected computer.",
          )}
          value={settings.channelAutoPlacement}
          disabled={!allowed}
          onValueChange={(value) => save({ channelAutoPlacement: value })}
        />
      </SettingsSection>
      <SettingsSection title={gt("Model")}>
        <SettingsRow
          icon="cube"
          label={gt("GOAT Bot model")}
          value={saving ? gt("Saving…") : modelState.summaryLabel}
          disabled={!modelAllowed}
          onPress={() => setPickerOpen((open) => !open)}
        />
        {pickerOpen ? (
          <>
            {modelState.choices.map((choice) => (
              <SettingsChoiceRow
                key={choice.key}
                label={choice.label}
                description={choice.providerLabel}
                selected={
                  modelState.separate &&
                  modelState.selection.instanceId === choice.instanceId &&
                  modelState.selection.model === choice.model
                }
                separated
                disabled={!modelAllowed}
                onPress={() => {
                  setPickerOpen(false);
                  if (
                    !modelState.separate ||
                    modelState.selection.instanceId !== choice.instanceId ||
                    modelState.selection.model !== choice.model
                  ) {
                    save({ goatBotModelSelection: choice.selection });
                  }
                }}
              />
            ))}
          </>
        ) : null}
      </SettingsSection>
      <Text className="text-foreground-muted">
        {gt("The model GOAT Bot uses when it looks into something itself.")}
      </Text>
      {mainBot ? (
        <MobileBackupModelsSection
          environmentId={environmentId}
          botId={mainBot.botId}
          botName="GOAT Bot"
          botSelection={{ instanceId: modelState.selection.instanceId, model: modelState.selection.model }}
          choices={modelState.choices}
          allowed={modelAllowed}
        />
      ) : null}
      {error ? (
        <Text accessibilityRole="alert" className="text-danger-foreground">
          {error}
        </Text>
      ) : null}
    </>
  );
}
