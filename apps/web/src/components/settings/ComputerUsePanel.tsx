import { useGT } from "gt-react";
import { computerUseReadinessSteps } from "@goat/client-runtime/computerUse/readinessSteps";
import { BUILTIN_SKILLS, type CuaHostStatus } from "@goat/contracts";
import * as Schema from "effect/Schema";
import { useState } from "react";

import { ChevronRightIcon } from "~/components/solar";
import { useLocalStorage } from "~/hooks/useLocalStorage";
import { cn } from "~/lib/utils";
import { ComputerUseReadiness } from "../computerUse/ComputerUseReadiness";
import { Button } from "../ui/button";
import { Collapsible, CollapsiblePanel, CollapsibleTrigger } from "../ui/collapsible";
import { Switch } from "../ui/switch";
import { CuaGrantTroubleshooting } from "./CuaGrantSteps";
import {
  computerUseStatusText,
  computerUseUnavailable,
  cuaHostRequirements,
  withLiveGrants,
  type CuaPermission,
} from "./CuaSetupDialog.logic";
import { SettingsRow, useSettingsSearchTargetId } from "./settingsLayout";
import { useTranslatedSearchableSetting } from "./useTranslatedSearchableSetting";
import {
  useComputerUseAutoSetup,
  type ComputerUseAutoSetup,
  type ComputerUseSetupActions,
} from "./useComputerUseAutoSetup";

export const COMPUTER_USE_ADVANCED_STORAGE_KEY = "goat:settings:computer-use-advanced-open";
// Settings search jumps that land on a row inside Advanced.
const ADVANCED_TARGETS: ReadonlySet<string> = new Set([
  "computer-use-skill",
  "screen-code-skill",
  "computer-use-keep-current-space",
  "computer-use-move-pointer",
  "computer-use-strict-input-guards",
  "computer-use-keep-typed-text",
]);

export interface ComputerUseSettingsPatch {
  readonly enableCua?: boolean;
  readonly disabledBuiltInSkills?: ReadonlyArray<string>;
  readonly cuaStrictInputGuards?: boolean;
  readonly cuaKeepCurrentSpace?: boolean;
  readonly cuaMovePointer?: "never" | "allowed";
  readonly computerUseKeepTypedText?: boolean;
  readonly cuaAllowedApps?: ReadonlyArray<string>;
}

interface StatusLine {
  readonly text: string;
  readonly error?: boolean;
  readonly grant?: CuaPermission;
  readonly retry?: boolean;
  /** The retry button's words when it is not a failed setup that is run again. */
  readonly retryLabel?: string;
  /** This desktop can run the check that proves capture and the tree, and nothing has. */
  readonly check?: boolean;
  readonly relaunch?: boolean;
  readonly hint?: string | null;
  readonly hintError?: boolean;
}

type Readiness = ReturnType<typeof computerUseReadinessSteps>;

/**
 * Whether the host's own report speaks against computer use working: a failure, a screen it
 * cannot use, or a grant, helper or capture step it reports as blocked. Tools that are not
 * running yet do not count, since a passing check stops its own helper until the next turn.
 */
function hostRejects(status: CuaHostStatus | null): boolean {
  if (status === null) return false;
  if (status.failure || status.display?.capability === "unavailable") return true;
  if (!status.readiness) return false;
  // A Mac whose helper lost its proof (a restart, an update or a wake) shows that step as not
  // checked rather than unsupported; it still ends a Ready this session's check gave.
  const { helper, capture, tree } = status.readiness;
  if (
    status.platform === "darwin" &&
    helper === "authenticated" &&
    capture === "pending" &&
    tree === "unavailable"
  )
    return true;
  const { steps } = computerUseReadinessSteps({
    readiness: status.readiness,
    platform: status.platform,
    tools: status.tools,
    signals: status.signals,
  });
  return steps.some(
    (step) => step.id !== "tools" && (step.state === "blocked" || step.state === "unsupported"),
  );
}

/**
 * The one line under the switch. A live grant read outranks the host's report, which trails it;
 * any failure the host reports outranks this session's passing check, since a failure carries no
 * generation that would prove it older.
 */
function statusLine(input: Parameters<typeof setupLine>[0]): StatusLine | null {
  const line = setupLine(input);
  const notice = input.setup.notice;
  if (!notice) return line;
  // A failed action keeps the line's own way forward, such as the grant's Open button.
  if (line?.grant) return { ...line, hint: notice, hintError: true };
  return { text: notice, error: true, retry: line?.retry ?? false, check: line?.check ?? false };
}

function grantTitle(permission: CuaPermission, gt: ReturnType<typeof useGT>): string {
  return permission === "accessibility"
    ? gt("Accessibility")
    : gt("Screen & System Audio Recording");
}

function setupLine(input: {
  readonly gt: ReturnType<typeof useGT>;
  readonly setup: ComputerUseAutoSetup;
  readonly status: CuaHostStatus | null;
  readonly error: string | null;
  readonly localMac: boolean;
  readonly localCheck: boolean;
  readonly hostLabel: string;
  readonly readiness: Readiness;
}): StatusLine | null {
  const { gt, setup, status, error, localMac, localCheck } = input;
  const { phase } = setup;
  if (phase.step === "failed")
    return { text: phase.message, error: true, retry: true, relaunch: phase.relaunch };
  // Off, here or elsewhere, outranks whatever setup this client still has in flight.
  if (!setup.on) {
    const text = computerUseStatusText({ enabled: false, status, error });
    return text ? { text } : null;
  }
  if (setup.busy) return { text: gt("Setting up…") };
  // No answer says nothing about the grants, so neither the grant nor a restart is offered. A
  // host that is ready and not being set up stays so: its proof is a real capture, and these
  // reads only look for a grant that was taken away.
  const settled = phase.step === "ready" || (phase.step === "idle" && input.readiness.ready);
  if (localMac && setup.unanswered && !settled)
    return {
      text: setup.unanswered.message,
      error: true,
      retry: true,
      retryLabel: gt("Try again"),
      hint: gt("GOAT could not read the permissions, so it cannot tell whether one is missing."),
    };
  if (localMac && setup.unusable) return { text: setup.unusable, error: true, retry: true };
  if (localMac && setup.missing)
    return {
      text: gt("Needs your OK in System Settings: {grant}", {
        grant: grantTitle(setup.missing, gt),
      }),
      grant: setup.missing,
      relaunch: setup.needsRelaunch,
      hint:
        setup.pollError ??
        (setup.opened && setup.holder
          ? gt("Drag {app} into the list and turn on its switch. Setup continues on its own.", {
              app: setup.holder.name,
            })
          : null),
    };
  if (error || status === null)
    return { text: computerUseStatusText({ enabled: true, status, error }) ?? "" };
  if (status.failure) return { text: status.failure, error: true, retry: localCheck };
  if (status.display?.capability === "unavailable")
    return { text: status.display.reason, error: true };
  if (phase.step === "ready" || input.readiness.ready) {
    const limits = status.display?.capability === "partial" ? status.display.reason : null;
    const later = status.tools === "available" ? null : gt("Starts with the next agent turn.");
    if (!limits && !later) return { text: gt("Ready") };
    return {
      text: [limits ? gt("Ready with limits.") : gt("Ready."), later, limits]
        .filter(Boolean)
        .join(" "),
    };
  }
  const reported = status.readiness?.grants;
  if (
    !localMac &&
    status.platform === "darwin" &&
    reported &&
    (reported.accessibility !== "granted" || reported.screenCapture !== "granted")
  )
    return { text: cuaHostRequirements("darwin", input.hostLabel) };
  // GOAT keeps a check's proof only until it, its helper or the computer restarts, so an enabled
  // host is often unproven with nothing left to retry. The check restarts the driver, so it is
  // not offered while one serves an agent.
  const proven = status.readiness?.capture === "ready" && status.readiness.tree === "ready";
  return {
    text: computerUseStatusText({ enabled: true, status, error }) ?? "",
    check: localCheck && status.running !== true && !proven,
  };
}

/** Closed by default and remembered; a settings search for a row inside opens it for this visit. */
function useAdvancedOpen() {
  const [stored, setStored] = useLocalStorage(
    COMPUTER_USE_ADVANCED_STORAGE_KEY,
    false,
    Schema.Boolean,
  );
  const searchTargetId = useSettingsSearchTargetId();
  const [searchOpened, setSearchOpened] = useState(false);
  const [handled, setHandled] = useState<string | null>(null);
  if (
    searchTargetId !== null &&
    ADVANCED_TARGETS.has(searchTargetId) &&
    handled !== searchTargetId
  ) {
    setHandled(searchTargetId);
    setSearchOpened(true);
  }
  if (searchTargetId === null && handled !== null) setHandled(null);
  const setOpen = (next: boolean) => {
    setStored(next);
    if (!next) setSearchOpened(false);
  };
  return { open: stored || searchOpened, setOpen };
}

export function ComputerUsePanel({
  environmentId,
  hostLabel,
  enabled,
  canConfigure,
  status,
  error,
  localMac,
  localCheck,
  disabledSkills,
  keepCurrentSpace,
  movePointer,
  strictInputGuards,
  keepTypedText,
  save,
  bridge,
}: {
  environmentId: string;
  hostLabel: string;
  enabled: boolean;
  canConfigure: boolean;
  status: CuaHostStatus | null;
  error: string | null;
  /** This desktop runs the host, so it can read, grant and prove its macOS permissions. */
  localMac: boolean;
  /** This desktop runs the host, so it can restart and prove its helper: macOS or Windows. */
  localCheck: boolean;
  disabledSkills: ReadonlyArray<string>;
  keepCurrentSpace: boolean;
  movePointer: "never" | "allowed";
  strictInputGuards: boolean;
  keepTypedText: boolean;
  save: (patch: ComputerUseSettingsPatch) => Promise<string | null>;
  bridge: Omit<ComputerUseSetupActions, "save"> & {
    readonly reveal?: (() => Promise<void>) | undefined;
  };
}) {
  const gt = useGT();
  const localizedSetting = useTranslatedSearchableSetting();
  const setup = useComputerUseAutoSetup({
    queueKey: environmentId,
    enabled,
    localMac,
    localCheck,
    hostRejects: hostRejects(status),
    actions: { ...bridge, save: (patch) => save(patch) },
  });
  const advanced = useAdvancedOpen();
  const [revealError, setRevealError] = useState<string | null>(null);
  const supported = status !== null && !computerUseUnavailable(status);
  const readinessInput = {
    platform: status?.platform,
    machine: hostLabel,
    readiness: withLiveGrants(status?.readiness, setup.holder),
    tools: status?.tools,
    signals: status?.signals,
    block: status?.block,
    failure: status?.failure,
    display: status?.display,
  };
  const line = statusLine({
    gt,
    setup,
    status,
    error,
    localMac,
    localCheck,
    hostLabel,
    readiness: computerUseReadinessSteps(readinessInput),
  });
  const reveal = bridge.reveal;

  return (
    <>
      <SettingsRow
        {...localizedSetting("computer-use")}
        serverScoped
        settingKeys={["enableCua"]}
        description={gt(
          "Let agents see and use apps on {host}. By default every app and foreground action is allowed without an approval card, including unattended work; Strict input guards opts into restrictions. Turning it on sets everything up; turning it off stops computer use right away.",
          { host: hostLabel },
        )}
        status={
          line || (setup.on && !advanced.open) ? (
            <ComputerUseStatus
              line={line}
              setup={setup}
              canConfigure={canConfigure}
              onDetails={setup.on && !advanced.open ? () => advanced.setOpen(true) : undefined}
            />
          ) : undefined
        }
        control={
          <Switch
            aria-label={gt("Computer use")}
            checked={setup.on}
            disabled={!canConfigure || (!setup.on && !supported)}
            onCheckedChange={(checked) => void (checked ? setup.start() : setup.stop())}
          />
        }
      />
      <Collapsible open={advanced.open} onOpenChange={advanced.setOpen}>
        <CollapsibleTrigger className="flex min-h-10 w-full items-center gap-2 px-3 text-left text-sm text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring sm:px-4">
          <ChevronRightIcon
            aria-hidden
            className={cn(
              "size-4 shrink-0 transition-transform duration-150 motion-reduce:transition-none",
              advanced.open && "rotate-90",
            )}
          />
          {gt("Advanced")}
        </CollapsibleTrigger>
        <CollapsiblePanel>
          <div className="border-t border-border/50 pt-3 *:not-first:border-t *:not-first:border-border/50 [&>[data-slot=settings-row]]:rounded-none">
            <ComputerUseReadiness
              {...readinessInput}
              renderGrantAction={(grant) =>
                // A switch macOS shows on but refuses is fixed in System Settings, on this Mac.
                grant === "accessibility" &&
                localMac &&
                readinessInput.readiness?.blockers.includes("accessibilityStale")
                  ? {
                      action: (
                        <Button
                          size="compact"
                          variant="outline"
                          onClick={() => void bridge.openGuide("accessibility").catch(() => {})}
                        >
                          {gt("Open Accessibility settings")}
                        </Button>
                      ),
                    }
                  : { action: null }
              }
            />
            {localMac && setup.holder ? (
              <div className="space-y-2 px-4 py-3">
                <CuaGrantTroubleshooting
                  grants={setup.holder}
                  onReveal={
                    reveal
                      ? () =>
                          void reveal().catch(() =>
                            setRevealError(
                              gt("Could not show {app} in Finder.", {
                                app: setup.holder?.name ?? gt("the helper"),
                              }),
                            ),
                          )
                      : undefined
                  }
                />
                {revealError ? (
                  <p role="alert" className="text-xs text-destructive">
                    {revealError}
                  </p>
                ) : null}
              </div>
            ) : null}
            {status?.platform === "darwin" && (
              <SettingSwitchRow
                {...localizedSetting("computer-use-keep-current-space")}
                settingKey="cuaKeepCurrentSpace"
                label={gt("Keep my current Space")}
                description={gt(
                  "Agents can work in background windows. Bringing a window forward from another Space requires your approval each time.",
                )}
                checked={keepCurrentSpace}
                canConfigure={canConfigure}
                onChange={(checked) => save({ cuaKeepCurrentSpace: checked })}
              />
            )}
            <SettingSwitchRow
              {...localizedSetting("computer-use-move-pointer")}
              settingKey="cuaMovePointer"
              description={gt(
                "Applies with strict input guards on. Off keeps your pointer where you put it: agents click through element tokens, the keyboard and background clicks. On lets a full access agent move your pointer when an app ignores background clicks.",
              )}
              label={gt("Let agents move my pointer")}
              checked={movePointer === "allowed"}
              canConfigure={canConfigure}
              onChange={(checked) => save({ cuaMovePointer: checked ? "allowed" : "never" })}
            />
            <SettingSwitchRow
              {...localizedSetting("computer-use-strict-input-guards")}
              settingKey="cuaStrictInputGuards"
              description={gt(
                "Off by default: all apps and foreground actions are allowed without an approval card, and agents see what the OS and driver refuse. On restores app and foreground approvals, protected and denied app rules, unattended-origin limits, and input checks such as chat-send confirmation and paste refusal.",
              )}
              label={gt("Strict input guards")}
              checked={strictInputGuards}
              canConfigure={canConfigure}
              onChange={(checked) => save({ cuaStrictInputGuards: checked })}
            />
            <SettingSwitchRow
              {...localizedSetting("computer-use-keep-typed-text")}
              settingKey="computerUseKeepTypedText"
              description={gt(
                "Keep text only when GOAT confirms it reached a normal browser field. Desktop typing and protected fields stay redacted.",
              )}
              label={gt("Keep typed text")}
              checked={keepTypedText}
              canConfigure={canConfigure}
              onChange={(checked) => save({ computerUseKeepTypedText: checked })}
            />
            <BuiltInSkillRows
              disabledSkills={disabledSkills}
              canConfigure={canConfigure}
              save={save}
            />
          </div>
        </CollapsiblePanel>
      </Collapsible>
    </>
  );
}

function ComputerUseStatus({
  line,
  setup,
  canConfigure,
  onDetails,
}: {
  line: StatusLine | null;
  setup: ComputerUseAutoSetup;
  canConfigure: boolean;
  onDetails: (() => void) | undefined;
}) {
  const gt = useGT();
  const grant = line?.grant;
  return (
    <div className="space-y-1">
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
        {line ? (
          <span role="status" className={line.error ? "text-destructive" : undefined}>
            {line.text}
          </span>
        ) : null}
        {grant ? (
          <Button
            size="compact"
            variant={setup.opened === grant ? "outline" : "default"}
            disabled={setup.opening}
            aria-label={
              setup.opened === grant
                ? gt("Open again: {grant} in System Settings", { grant: grantTitle(grant, gt) })
                : gt("Open: {grant} in System Settings", { grant: grantTitle(grant, gt) })
            }
            onClick={() => setup.openGrant(grant)}
          >
            {setup.opened === grant ? gt("Open again") : gt("Open")}
          </Button>
        ) : null}
        {line?.retry ? (
          <Button
            size="compact"
            variant="outline"
            disabled={!canConfigure}
            onClick={() => void setup.start()}
          >
            {line.retryLabel ?? gt("Retry setup")}
          </Button>
        ) : line?.check ? (
          <Button
            size="compact"
            variant="outline"
            disabled={!canConfigure}
            onClick={() => void setup.start()}
          >
            {gt("Run check")}
          </Button>
        ) : null}
        {line?.relaunch && setup.relaunch ? (
          <Button size="compact" variant="outline" onClick={setup.relaunch}>
            {gt("Quit & reopen")}
          </Button>
        ) : null}
        {onDetails ? (
          <Button size="compact" variant="link" onClick={onDetails}>
            {gt("Details")}
          </Button>
        ) : null}
      </div>
      {line?.hint ? (
        <p
          role={line.hintError ? "alert" : undefined}
          className={line.hintError ? "text-xs text-destructive" : "text-xs text-muted-foreground"}
        >
          {line.hint}
        </p>
      ) : null}
    </div>
  );
}

function BuiltInSkillRows({
  disabledSkills,
  canConfigure,
  save,
}: {
  disabledSkills: ReadonlyArray<string>;
  canConfigure: boolean;
  save: (patch: ComputerUseSettingsPatch) => Promise<string | null>;
}) {
  const gt = useGT();
  const localizedSetting = useTranslatedSearchableSetting();
  return BUILTIN_SKILLS.filter((skill) => skill.anyOf?.includes("computer-use")).map((skill) => (
    <SettingSwitchRow
      key={skill.name}
      {...localizedSetting(
        skill.name === "computer-use" ? "computer-use-skill" : "screen-code-skill",
      )}
      settingKey="disabledBuiltInSkills"
      description={
        skill.name === "screen-code"
          ? gt(
              "Built in. Teaches agents to run bounded screen cells on attached browser or desktop targets. Off keeps the tools without this guide.",
            )
          : gt(
              "Built in. Teaches agents to work one window at a time: look, act once, check the result, and hand sign-ins and other private steps to you. Off keeps the tools without the skill.",
            )
      }
      label={gt("{name} skill", { name: skill.displayName })}
      checked={!disabledSkills.includes(skill.name)}
      canConfigure={canConfigure}
      onChange={(checked) => {
        const others = disabledSkills.filter((name) => name !== skill.name);
        return save({ disabledBuiltInSkills: checked ? others : [...others, skill.name] });
      }}
    />
  ));
}

/** One server setting inside Advanced, with its own save state and error. */
function SettingSwitchRow({
  id,
  title,
  settingKey,
  description,
  label,
  checked,
  canConfigure,
  onChange,
}: {
  id: string;
  title: string;
  settingKey:
    | "disabledBuiltInSkills"
    | "cuaKeepCurrentSpace"
    | "cuaMovePointer"
    | "cuaStrictInputGuards"
    | "computerUseKeepTypedText";
  description: string;
  label: string;
  checked: boolean;
  canConfigure: boolean;
  onChange: (checked: boolean) => Promise<string | null>;
}) {
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  return (
    <SettingsRow
      id={id}
      title={title}
      serverScoped
      settingKeys={[settingKey]}
      description={description}
      status={saveError ? <span role="status">{saveError}</span> : undefined}
      control={
        <Switch
          aria-label={label}
          checked={checked}
          disabled={saving || !canConfigure}
          onCheckedChange={(next) => {
            setSaveError(null);
            setSaving(true);
            void onChange(next).then((failure) => {
              setSaving(false);
              setSaveError(failure);
            });
          }}
        />
      }
    />
  );
}
