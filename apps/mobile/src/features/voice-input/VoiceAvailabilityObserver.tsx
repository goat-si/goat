import { useAtomMount, useAtomValue } from "@effect/atom-react";
import { AuthOrchestrationOperateScope, type EnvironmentId } from "@goat2/contracts";
import * as Option from "effect/Option";
import { useEffect, useLayoutEffect, useRef } from "react";
import { Platform } from "react-native";

import { getLocalVoiceTranscriber } from "../../native/voiceTranscription";
import { mobilePreferencesAtom, updateMobilePreferencesAtom } from "../../state/preferences";
import { useEnvironmentScope, usePreparedConnection } from "../../state/session";
import { voiceRequestContextsAtom } from "./voiceEnvironment";
import { voiceGrantAtom } from "./voiceGrant";

export interface VoiceAvailabilitySnapshot {
  readonly isAvailable: boolean;
  readonly isAvailableForEnvironment: (environmentId: EnvironmentId | null) => boolean;
}

/**
 * Deferred voice availability observer: loads native speech availability probing, Keychain voice
 * grant reading, and connection voice contexts only once a composer requests voice availability.
 */
export function VoiceAvailabilityObserver(props: {
  readonly showcaseActive: boolean;
  readonly onAvailabilityChange: (snapshot: VoiceAvailabilitySnapshot) => void;
  readonly onGrantInvalidated: () => void;
}) {
  const { showcaseActive, onAvailabilityChange, onGrantInvalidated } = props;
  const remoteContexts = useAtomValue(voiceRequestContextsAtom);
  const voiceGrant = useAtomValue(voiceGrantAtom);
  const grantedScope = useEnvironmentScope(
    voiceGrant?.environmentId ?? null,
    AuthOrchestrationOperateScope,
  );
  const grantedConnection = usePreparedConnection(voiceGrant?.environmentId ?? null);
  useAtomMount(mobilePreferencesAtom);
  useAtomMount(updateMobilePreferencesAtom);

  const localAvailable = getLocalVoiceTranscriber() !== null || showcaseActive;
  const selectedAvailable =
    voiceGrant !== null &&
    voiceGrant !== undefined &&
    Platform.OS === "ios" &&
    grantedScope &&
    Option.isSome(grantedConnection) &&
    grantedConnection.value.target._tag !== "HubProxyConnectionTarget" &&
    remoteContexts.has(voiceGrant.environmentId);

  const grantIdentity = voiceGrant === undefined ? "loading" : (voiceGrant?.id ?? "device");
  const previousGrant = useRef({ identity: grantIdentity, available: selectedAvailable });

  // oxlint-disable-next-line goat/react-effect-budget -- Stop microphone and network work when consent or its connection changes.
  useEffect(() => {
    const previous = previousGrant.current;
    previousGrant.current = { identity: grantIdentity, available: selectedAvailable };
    if (previous.identity !== grantIdentity || (previous.available && !selectedAvailable)) {
      onGrantInvalidated();
    }
  }, [grantIdentity, onGrantInvalidated, selectedAvailable]);

  const isAvailable =
    voiceGrant === undefined
      ? false
      : voiceGrant !== null
        ? selectedAvailable
        : localAvailable || (Platform.OS === "ios" && remoteContexts.size > 0);

  // oxlint-disable-next-line goat/react-effect-budget -- Publish deferred voice availability snapshot to VoiceInputProvider.
  useLayoutEffect(() => {
    onAvailabilityChange({
      isAvailable,
      isAvailableForEnvironment: (environmentId: EnvironmentId | null) =>
        voiceGrant === undefined
          ? false
          : voiceGrant !== null
            ? selectedAvailable
            : localAvailable ||
              (Platform.OS === "ios" &&
                environmentId !== null &&
                remoteContexts.has(environmentId)),
    });
  }, [isAvailable, localAvailable, onAvailabilityChange, remoteContexts, selectedAvailable, voiceGrant]);

  return null;
}
