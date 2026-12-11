import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId } from "@goat2/contracts";
import { useFocusEffect } from "@react-navigation/native";
import { useCallback, useState } from "react";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";
import { createRuntimeCommand } from "@goat2/client-runtime/state/runtime";
import { connectionAtomRuntime } from "../../connection/runtime";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  loadHubEnvironmentId,
  rememberHubEnvironment,
  setHubEnvironment,
  storedHubIdAtom,
} from "./hubEnvironment";

const loadHub = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile:hub:load",
  execute: loadHubEnvironmentId,
});
const setHubCmd = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile:hub:set",
  execute: setHubEnvironment,
});
const rememberHub = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile:hub:remember",
  execute: rememberHubEnvironment,
});

export function useStoredHubEnvironment() {
  const load = useAtomCommand(loadHub, { reportFailure: false });
  const setHubAction = useAtomCommand(setHubCmd, { reportFailure: false });
  const remember = useAtomCommand(rememberHub, { reportFailure: false });
  const storedHubId = useAtomValue(storedHubIdAtom);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useFocusEffect(
    useCallback(() => {
      let active = true;
      void load(undefined).then((result) => {
        if (!active) return;
        if (AsyncResult.isSuccess(result)) {
          setError(null);
          setLoaded(true);
        } else {
          setError("Couldn't load the saved hub. Reopen this screen to try again.");
        }
      });
      return () => {
        active = false;
      };
    }, [load]),
  );

  const setHub = useCallback(
    async (environmentId: EnvironmentId) => {
      const result = await setHubAction(environmentId);
      if (AsyncResult.isFailure(result)) throw Cause.squash(result.cause);
    },
    [setHubAction],
  );

  const rememberEnvironment = useCallback(
    async (input: Parameters<typeof rememberHubEnvironment>[0]) => {
      const result = await remember(input);
      if (AsyncResult.isFailure(result)) throw Cause.squash(result.cause);
    },
    [remember],
  );

  return {
    storedHubId,
    loaded,
    error,
    setHubEnvironment: setHub,
    rememberHubEnvironment: rememberEnvironment,
  };
}
