// Bot Home > Primary computer (W2-Pool Step 3, host_status.poolBrain), the phone's copy of the desktop Bot home card
// (apps/web/src/bot-home/PoolPrimaryCard.tsx). It shows the two availability axes apart: who answers for the main bot
// now (the brain) and whether the primary computer is awake, then lets the owner pick the primary computer or Auto with
// the desktop's flow: confirm, Switching, done with Switch back, or the host's reason with Try again. Drawn only while
// the paired host sends poolBrain, so with the Pool off the Home is unchanged.
import type { EnvironmentId } from "@goat2/contracts";
import {
  poolAvailability,
  poolMachineName,
  poolPrimaryChoices,
  type PoolBrainStatus,
  type PoolMachine,
  type PoolPrimaryChoice,
  type PoolPrimaryOutcome,
} from "@goat2/client/pool-brain";
import { useState, type ReactNode } from "react";
import { View } from "react-native";

import { AppText } from "../../../components/ui/AppText";
import { Button } from "../../../components/ui/Button";
import { ListChoiceRow } from "../../../components/ui/ListChoiceRow";
import { ListRow } from "../../../components/ui/ListRow";
import { ListRowLayout } from "../../../components/ui/ListRowLayout";
import { ListSection } from "../../../components/ui/ListSection";
import { useSafeGT } from "../../../i18n/safeGT";
import { useSetMobilePoolPrimary } from "./mobilePoolCommand";
import { useMobilePoolBrain, useMobilePoolMachines } from "./mobilePoolState";

type Phase =
  | { readonly kind: "idle" }
  | { readonly kind: "choose" }
  | { readonly kind: "confirm"; readonly target: string | null }
  | { readonly kind: "pending"; readonly target: string | null; readonly previous: string | null }
  // seen: the primary the status named when the answer came; a later change by another client ends this phase.
  | { readonly kind: "done"; readonly target: string | null; readonly previous: string | null; readonly seen: string | null }
  | { readonly kind: "error"; readonly target: string | null; readonly previous: string | null; readonly message: string | null };

export interface PoolPrimaryCardProps {
  readonly brain: PoolBrainStatus;
  readonly machines: readonly PoolMachine[];
  readonly onSet: (target: string | null) => Promise<PoolPrimaryOutcome>;
}

function StatusLine(props: { readonly text: string; readonly children?: ReactNode }) {
  return (
    <View accessibilityLiveRegion="polite" className="gap-3 border-t border-border-subtle px-4 py-3">
      <AppText textRole="body" className="text-foreground">
        {props.text}
      </AppText>
      {props.children ? <View className="flex-row flex-wrap gap-2">{props.children}</View> : null}
    </View>
  );
}

export function PoolPrimaryCard({ brain, machines, onSet }: PoolPrimaryCardProps) {
  const gt = useSafeGT();
  const [shown, setPhase] = useState<Phase>({ kind: "idle" });
  const current = brain.primarySet ?? null;
  // Another client changed the primary after this one's answer: show what host_status says, not the old result.
  const phase: Phase =
    shown.kind === "done" && current !== shown.seen && current !== shown.target ? { kind: "idle" } : shown;
  if (shown.kind === "done" && phase.kind === "idle") setPhase(phase);
  else if (shown.kind === "done" && current === shown.target && current !== shown.seen) setPhase({ ...shown, seen: current });
  const availability = poolAvailability(brain);
  const name = (nodeId: string) => poolMachineName(machines, nodeId);
  const auto = gt("Auto");

  const run = (target: string | null, previous: string | null) => {
    setPhase({ kind: "pending", target, previous });
    void onSet(target).then((outcome) =>
      setPhase(
        outcome.ok
          ? { kind: "done", target: outcome.primarySet, previous, seen: current }
          : { kind: "error", target, previous, message: outcome.message },
      ),
    );
  };
  const choose = (target: string | null) =>
    setPhase(target === current ? { kind: "idle" } : { kind: "confirm", target });
  const choiceLabel = (choice: PoolPrimaryChoice) =>
    choice.local
      ? gt("{name} (this computer)", { name: choice.name })
      : choice.online
        ? choice.name
        : gt("{name} (asleep or offline)", { name: choice.name });

  // The pick shows while it is asked, sent, refused or just done (host_status catches up a moment later).
  const selected = phase.kind === "confirm" || phase.kind === "pending" || phase.kind === "done" || phase.kind === "error" ? phase.target : current;
  const selectedLabel =
    selected === null
      ? brain.primary
        ? gt("Auto · {name}", { name: name(brain.primary) })
        : auto
      : name(selected);

  return (
    <ListSection
      title={gt("Primary computer")}
      footer={gt("The primary computer answers for the main bot whenever it is awake. Another desktop stands in while it sleeps.")}
    >
      <View accessible accessibilityLabel={availability.answering ? gt("Answering now: {name}", { name: name(availability.answering) }) : gt("No computer is answering")}>
        <ListRowLayout
          icon="brain"
          label={availability.answering ? name(availability.answering) : gt("No computer is answering")}
          description={
            availability.answering
              ? gt("Answering for the main bot now")
              : availability.kind === "waiting"
                ? gt("Messages wait until a computer that can answer is back")
                : undefined
          }
        />
      </View>
      <View className="border-t border-border-subtle">
        <ListRowLayout
          icon={availability.primaryMachine === "asleep" ? "moon" : "desktopcomputer"}
          label={availability.primary ? name(availability.primary) : gt("Not known yet")}
          description={
            availability.primaryMachine === "asleep"
              ? gt("Primary computer · Asleep or offline")
              : availability.primaryMachine === "awake"
                ? gt("Primary computer · Awake")
                : gt("Primary computer")
          }
        />
      </View>
      <View className="border-t border-border-subtle">
        <ListRow
          label={gt("Choose the primary computer")}
          detail={selectedLabel}
          disabled={phase.kind === "pending"}
          onPress={() => setPhase(phase.kind === "choose" ? { kind: "idle" } : { kind: "choose" })}
        />
      </View>
      {phase.kind === "choose" ? (
        <View accessibilityRole="radiogroup">
          <ListChoiceRow separated label={gt("Auto (the main bot's computer)")} selected={current === null} onPress={() => choose(null)} />
          {poolPrimaryChoices(brain, machines).map((choice) => (
            <ListChoiceRow
              key={choice.nodeId}
              separated
              label={choiceLabel(choice)}
              selected={current === choice.nodeId}
              onPress={() => choose(choice.nodeId)}
            />
          ))}
        </View>
      ) : null}
      {phase.kind === "confirm" ? (
        <StatusLine
          text={
            phase.target === null
              ? gt("Go back to Auto? The main bot's computer becomes the primary computer again.")
              : gt("Make {name} the primary computer? It answers for the main bot whenever it is awake.", { name: name(phase.target) })
          }
        >
          <Button compact tone="contrast" label={gt("Switch")} onPress={() => run(phase.target, current)} />
          <Button compact tone="text" label={gt("Cancel")} onPress={() => setPhase({ kind: "idle" })} />
        </StatusLine>
      ) : null}
      {phase.kind === "pending" ? <StatusLine text={gt("Switching…")} /> : null}
      {phase.kind === "done" ? (
        <StatusLine
          text={phase.target === null ? gt("The primary computer is back on Auto.") : gt("{name} is now the primary computer.", { name: name(phase.target) })}
        >
          {phase.previous !== phase.target ? (
            <Button
              compact
              label={phase.previous === null ? gt("Switch back to Auto") : gt("Switch back to {name}", { name: name(phase.previous) })}
              onPress={() => run(phase.previous, phase.target)}
            />
          ) : null}
        </StatusLine>
      ) : null}
      {phase.kind === "error" ? (
        <StatusLine
          text={phase.message ? gt("Could not switch the primary computer: {reason}", { reason: phase.message }) : gt("Could not switch the primary computer.")}
        >
          <Button compact label={gt("Try again")} onPress={() => run(phase.target, phase.previous)} />
          <Button compact tone="text" label={gt("Cancel")} onPress={() => setPhase({ kind: "idle" })} />
        </StatusLine>
      ) : null}
    </ListSection>
  );
}

/** The card on the paired host: nothing until it sends host_status.poolBrain (the Pool off draws nothing). */
export function HostPoolPrimaryCard({ environmentId }: { readonly environmentId: EnvironmentId | null }) {
  const brain = useMobilePoolBrain(environmentId);
  const machines = useMobilePoolMachines(environmentId);
  const onSet = useSetMobilePoolPrimary(environmentId);
  return brain === null ? null : <PoolPrimaryCard brain={brain} machines={machines} onSet={onSet} />;
}
