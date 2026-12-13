import { useRef, useState } from "react";
import { Pressable } from "react-native";

import { useSafeGT } from "../../i18n/safeGT";
import { AppText } from "./AppText";
import { ListRowLayout, type ListRowContentProps } from "./ListRowLayout";
import { ThemedSwitch } from "./ThemedSwitch";

/** How long a saved switch keeps its new position while the stored value catches up. */
export const LIST_TOGGLE_SAVED_ECHO_MS = 1_500;

interface PendingToggle {
  readonly value: boolean;
  readonly from: boolean;
  readonly saved: boolean;
}

function isThenable(value: unknown): value is PromiseLike<unknown> {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { readonly then?: unknown }).then === "function"
  );
}

/** A save resolving to false or to a Failure result did not change the stored value. */
function saveFailed(result: unknown): boolean {
  return (
    result === false ||
    (typeof result === "object" &&
      result !== null &&
      (result as { readonly _tag?: unknown })._tag === "Failure")
  );
}

/**
 * A switch row. When onValueChange returns a promise (a save on the host), the switch moves
 * at once and ignores further toggles until that save settles: a failed save puts it back,
 * a successful one holds the new position until the stored value arrives, for at most
 * LIST_TOGGLE_SAVED_ECHO_MS.
 */
export function ListToggleRow(
  props: Omit<ListRowContentProps, "detail"> & {
    readonly value: boolean | null;
    readonly onValueChange: (value: boolean) => unknown;
  },
) {
  const gt = useSafeGT();
  const [picked, setPicked] = useState(false);
  const [pending, setPending] = useState<PendingToggle | null>(null);
  const saving = useRef(false);
  const pick = (value: boolean) => {
    setPicked(value);
    props.onValueChange(value);
  };
  const toggle = (value: boolean) => {
    if (saving.current || props.value === null) return;
    const result = props.onValueChange(value);
    if (!isThenable(result)) return;
    saving.current = true;
    const entry: PendingToggle = { value, from: props.value, saved: false };
    setPending(entry);
    const settle = (failed: boolean) => {
      saving.current = false;
      if (failed) {
        setPending((current) => (current === entry ? null : current));
        return;
      }
      const saved: PendingToggle = { ...entry, saved: true };
      setPending((current) => (current === entry ? saved : current));
      setTimeout(() => {
        setPending((current) => (current === saved ? null : current));
      }, LIST_TOGGLE_SAVED_ECHO_MS);
    };
    result.then(
      (outcome) => settle(saveFailed(outcome)),
      () => settle(true),
    );
  };
  const showPending = pending !== null && (!pending.saved || props.value === pending.from);
  return (
    <ListRowLayout
      icon={props.icon}
      label={props.label}
      description={props.description}
      disabled={props.disabled}
      accessory={
        props.value === null ? (
          <Pressable
            accessibilityLabel={
              picked
                ? gt("Set {label} off for selected environments", { label: props.label })
                : gt("Set {label} on for selected environments", { label: props.label })
            }
            accessibilityRole="button"
            accessibilityHint={props.description}
            accessibilityState={{ disabled: Boolean(props.disabled) }}
            disabled={props.disabled}
            className="rounded-full bg-subtle px-3 py-2 active:opacity-70"
            onPress={() => pick(!picked)}
          >
            <AppText className="text-sm font-goat-medium text-foreground">
              {picked ? gt("Mixed · Set off") : gt("Mixed · Set on")}
            </AppText>
          </Pressable>
        ) : (
          <ThemedSwitch
            accessibilityLabel={props.label}
            accessibilityHint={props.description}
            disabled={props.disabled}
            style={{ alignSelf: "center" }}
            onValueChange={toggle}
            value={showPending ? pending.value : props.value}
          />
        )
      }
    />
  );
}
