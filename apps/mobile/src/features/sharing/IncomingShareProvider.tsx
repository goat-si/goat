import * as Dialog from "../../components/ui/Dialog";
import Constants from "expo-constants";
import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { AppState, Platform } from "react-native";

import type { IncomingShareDestination, IncomingShareDraft } from "./incoming-share-model";
import { coalescedRun } from "../../lib/coalescedRun";

type IncomingShareContextValue = {
  readonly pendingShare: IncomingShareDraft | null;
  readonly isLoading: boolean;
  readonly error: Error | null;
  readonly getShare: (shareId: string) => IncomingShareDraft | null;
  readonly reserveShare: (shareId: string, destination: IncomingShareDestination) => Promise<void>;
  readonly releaseShareReservation: (
    shareId: string,
    expectedDestination: IncomingShareDestination,
  ) => Promise<void>;
  readonly consumeShare: (shareId: string) => Promise<void>;
  readonly refresh: () => Promise<void>;
};

const IncomingShareContext = React.createContext<IncomingShareContextValue | null>(null);

function receiveSharingEnabled(): boolean {
  if (Platform.OS === "android") {
    return true;
  }
  if (Platform.OS !== "ios") {
    return false;
  }
  return Constants.expoConfig?.extra?.iosPersonalTeamBuild !== true;
}


type IncomingShareRuntimeModule = typeof import("./incomingShareRuntime");

// expo-sharing, expo-crypto, the inbox and its storage load one tick after the provider mounts.
let incomingShareRuntimeModule: IncomingShareRuntimeModule | undefined;
function loadIncomingShareInbox() {
  incomingShareRuntimeModule ??= require("./incomingShareRuntime") as IncomingShareRuntimeModule;
  return incomingShareRuntimeModule.incomingShareInbox;
}

export function IncomingShareProvider(props: React.PropsWithChildren) {
  const enabled = receiveSharingEnabled();
  const [drafts, setDrafts] = useState<ReadonlyArray<IncomingShareDraft>>([]);
  const [isLoading, setIsLoading] = useState(true);
  const [error, setError] = useState<Error | null>(null);

  const mountedRef = useRef(false);
  const refreshRef = useRef<(() => Promise<void>) | null>(null);

  useEffect(() => {
    let disposed = false;
    mountedRef.current = true;
    const run = coalescedRun(async () => {
      try {
        const snapshot = await loadIncomingShareInbox().refresh({ ingestNative: enabled });
        if (!disposed) {
          setDrafts(snapshot);
          setError(null);
        }
      } catch (cause) {
        const persisted = await Promise.resolve()
          .then(() => loadIncomingShareInbox().refresh({ ingestNative: false }))
          .catch(() => null);
        if (!disposed) {
          if (persisted) {
            setDrafts(persisted);
          }
          setError(cause instanceof Error ? cause : new Error("Could not import shared content."));
        }
      }
    });
    refreshRef.current = run;
    // The first check runs after the first frame; isLoading stays true until it settles, so a share
    // route opened at launch waits for it.
    const firstCheck = setTimeout(() => {
      void run().finally(() => {
        if (!disposed) {
          setIsLoading(false);
        }
      });
    }, 0);
    const subscription = enabled
      ? AppState.addEventListener("change", (state) => {
          if (state === "active") {
            void run();
          }
        })
      : undefined;
    return () => {
      disposed = true;
      mountedRef.current = false;
      refreshRef.current = null;
      clearTimeout(firstCheck);
      subscription?.remove();
    };
  }, [enabled]);

  async function refresh() {
    await refreshRef.current?.();
  }

  useEffect(() => {
    if (!error) {
      return;
    }
    Dialog.alert("Could not import shared content", error.message, [
      { text: "Dismiss", style: "cancel", onPress: () => setError(null) },
      {
        text: "Retry",
        onPress: () => {
          setError(null);
          void refresh();
        },
      },
    ]);
  }, [error, refresh]);

  const consumeShare = useCallback(async (shareId: string) => {
    const snapshot = await loadIncomingShareInbox().consume(shareId);
    if (mountedRef.current) {
      setDrafts(snapshot);
    }
  }, []);
  const reserveShare = useCallback(
    async (shareId: string, destination: IncomingShareDestination) => {
      const snapshot = await loadIncomingShareInbox().reserve(shareId, destination);
      if (mountedRef.current) {
        setDrafts(snapshot);
      }
    },
    [],
  );
  const releaseShareReservation = useCallback(
    async (shareId: string, expectedDestination: IncomingShareDestination) => {
      const snapshot = await loadIncomingShareInbox().releaseReservation(
        shareId,
        expectedDestination,
      );
      if (mountedRef.current) {
        setDrafts(snapshot);
      }
    },
    [],
  );
  const getShare = useCallback(
    (shareId: string) => drafts.find((draft) => draft.id === shareId) ?? null,
    [drafts],
  );

  const value = useMemo<IncomingShareContextValue>(
    () => ({
      pendingShare: drafts[0] ?? null,
      isLoading,
      error,
      getShare,
      releaseShareReservation,
      reserveShare,
      consumeShare,
      refresh,
    }),
    [
      consumeShare,
      drafts,
      error,
      getShare,
      isLoading,
      refresh,
      releaseShareReservation,
      reserveShare,
    ],
  );

  return (
    <IncomingShareContext.Provider value={value}>{props.children}</IncomingShareContext.Provider>
  );
}

export function useIncomingShare(): IncomingShareContextValue {
  const value = React.use(IncomingShareContext);
  if (value === null) {
    throw new Error("useIncomingShare must be used within IncomingShareProvider.");
  }
  return value;
}
