import { sanitizeAccessibleSecretLabel, shouldConcealFromAssistiveTree } from "@goat2/client";
import { useEffect, useRef, useState } from "react";
import { Platform, Pressable, View } from "react-native";

import { SymbolView } from "./AppSymbol";
import { AppText as Text } from "./AppText";
import { SecretRevealButton } from "./SecretRevealButton";
import { useSecretReveal } from "./useSecretReveal";
import { useSafeGT } from "../../i18n/safeGT";
import { loadClipboard, loadHaptics } from "../../native/lazyNativeModules";

const MASKED_DISPLAY = "••••••••••••";
const COPY_FEEDBACK_MS = 1800;

// Module-level so the React Compiler can lower the component (it cannot lower import() expressions).
function loadCopyModules() {
  return Promise.all([loadClipboard(), loadHaptics()]);
}

export interface ProtectedSecretValueProps {
  readonly value: string;
  readonly label?: string;
  readonly allowCopy?: boolean;
  readonly editable?: boolean;
}

/**
 * Reusable 4-layer protected secret/token reveal & copy surface for Mobile handoff cards:
 * - Masked by default with 500ms clickjacking-defense arming delay for both reveal & copy.
 * - 60s auto-hide timer and immediate re-mask on AppState backgrounding or Android window blur.
 * - Raw secret text stays concealed from passive assistive-tree readers (`accessibilityElementsHidden`
 *   and `importantForAccessibility="no-hide-descendants"`), never interpolated into labels.
 */
export function ProtectedSecretValue(props: ProtectedSecretValueProps) {
  const gt = useSafeGT();
  const active = props.editable !== false && props.value.length > 0;
  const [revealed, toggleRevealed, revealMeta] = useSecretReveal(
    active,
    Platform.OS === "android",
  );
  const [copied, setCopied] = useState(false);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const copyInFlightRef = useRef(false);
  const mountedRef = useRef(true);
  const liveStateRef = useRef({ active, armed: revealMeta.armed, value: props.value });
  useEffect(() => {
    liveStateRef.current = { active, armed: revealMeta.armed, value: props.value };
  }, [active, revealMeta.armed, props.value]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (copyTimerRef.current !== null) clearTimeout(copyTimerRef.current);
    };
  }, []);

  const safeLabel = sanitizeAccessibleSecretLabel(props.label, gt("Sensitive value"), props.value);
  const concealFromAx = shouldConcealFromAssistiveTree(revealed, props.value.length > 0);
  const copyDisabled = !active || !revealMeta.armed;

  const handleCopy = async () => {
    if (copyDisabled || copyInFlightRef.current) return;
    const snapshot = props.value;
    copyInFlightRef.current = true;
    const copySnapshot = async () => {
      const [Clipboard, Haptics] = await loadCopyModules();
      const current = liveStateRef.current;
      if (!mountedRef.current || !current.active || !current.armed || current.value !== snapshot) {
        return;
      }
      await Clipboard.setStringAsync(snapshot);
      if (!mountedRef.current) return;
      void Haptics.selectionAsync().catch(() => {});
      setCopied(true);
      if (copyTimerRef.current !== null) clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => {
        if (mountedRef.current) setCopied(false);
        copyTimerRef.current = null;
      }, COPY_FEEDBACK_MS);
    };
    // Clipboard write unavailable or refused: swallow, then always release the in-flight guard.
    await copySnapshot().catch(() => {});
    copyInFlightRef.current = false;
  };

  return (
    <View
      accessibilityLabel={safeLabel}
      className="flex-row items-center justify-between gap-2 rounded-2xl border border-border bg-card px-3 py-2"
    >
      <View className="min-w-0 flex-1 gap-0.5">
        <Text className="font-sans text-xs text-foreground-muted">{safeLabel}</Text>
        <Text
          selectable={revealed}
          accessibilityElementsHidden={concealFromAx}
          importantForAccessibility={concealFromAx ? "no-hide-descendants" : "auto"}
          className={
            revealed
              ? "font-mono text-base text-foreground"
              : "font-mono text-base tracking-widest text-foreground-muted"
          }
        >
          {revealed ? props.value : MASKED_DISPLAY}
        </Text>
        {revealed ? (
          <Text tabular className="font-sans text-xs text-foreground-muted">
            {gt("Hides in {seconds}s", { seconds: revealMeta.remainingAutoHideSeconds })}
          </Text>
        ) : null}
      </View>
      <View className="flex-row items-center gap-1">
        <SecretRevealButton
          revealed={revealed}
          armed={revealMeta.armed}
          disabled={!active}
          onPress={toggleRevealed}
        />
        {props.allowCopy ? (
          <Pressable
            onPress={() => void handleCopy()}
            disabled={copyDisabled}
            hitSlop={6}
            accessibilityRole="button"
            accessibilityState={{ disabled: copyDisabled, busy: !revealMeta.armed }}
            accessibilityLabel={copied ? gt("Copied") : gt("Copy sensitive value")}
            className={
              copyDisabled
                ? "size-10 items-center justify-center opacity-45"
                : "size-10 items-center justify-center"
            }
          >
            <SymbolView
              name={copied ? "checkmark" : "doc.on.doc"}
              size={16}
              tintColorClassName="accent-icon-muted"
            />
          </Pressable>
        ) : null}
      </View>
    </View>
  );
}
