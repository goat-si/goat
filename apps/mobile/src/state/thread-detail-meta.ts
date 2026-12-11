import {
  EMPTY_ENVIRONMENT_THREAD_STATE,
  type EnvironmentThreadState,
} from "@goat2/client-runtime/state/threads";
import * as Option from "effect/Option";

export interface ThreadDetailMeta {
  readonly hasDetail: boolean;
  readonly cacheRead: boolean;
  readonly status: EnvironmentThreadState["status"];
  readonly error: EnvironmentThreadState["error"];
  readonly history: EnvironmentThreadState["history"];
}

export const EMPTY_THREAD_DETAIL_META: ThreadDetailMeta = {
  hasDetail: false,
  cacheRead: false,
  status: EMPTY_ENVIRONMENT_THREAD_STATE.status,
  error: EMPTY_ENVIRONMENT_THREAD_STATE.error,
  history: EMPTY_ENVIRONMENT_THREAD_STATE.history,
};

/**
 * Projects narrow thread sync/history metadata while preserving object identity
 * across streamed text updates. Preserves the object-identity `cacheRead` check
 * so an offline cache miss (`state !== EMPTY_ENVIRONMENT_THREAD_STATE`) settles
 * instead of hanging on the loading screen.
 */
export function selectThreadDetailMeta(
  state: EnvironmentThreadState,
  previous: ThreadDetailMeta,
): ThreadDetailMeta {
  const hasDetail = Option.isSome(state.data);
  const cacheRead = state !== EMPTY_ENVIRONMENT_THREAD_STATE;
  if (
    previous.hasDetail === hasDetail &&
    previous.cacheRead === cacheRead &&
    previous.status === state.status &&
    Option.getOrNull(previous.error) === Option.getOrNull(state.error) &&
    previous.history === state.history
  ) {
    return previous;
  }
  return {
    hasDetail,
    cacheRead,
    status: state.status,
    error: state.error,
    history: state.history,
  };
}
