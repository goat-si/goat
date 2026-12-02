import {
  EMPTY_ENVIRONMENT_THREAD_STATE,
  type EnvironmentThreadState,
} from "@goat/client-runtime/state/threads";
import type { OrchestrationV2ThreadProjection } from "@goat/contracts";
import * as Option from "effect/Option";
import { expect, it } from "vite-plus/test";

import { EMPTY_THREAD_DETAIL_META, selectThreadDetailMeta } from "./thread-detail-meta";

it("marks cacheRead true on an offline cache miss distinct from the initial placeholder", () => {
  const beforeRead = selectThreadDetailMeta(
    EMPTY_ENVIRONMENT_THREAD_STATE,
    EMPTY_THREAD_DETAIL_META,
  );
  expect(beforeRead.cacheRead).toBe(false);
  expect(beforeRead.hasDetail).toBe(false);

  const cacheMiss: EnvironmentThreadState = { ...EMPTY_ENVIRONMENT_THREAD_STATE };
  const afterMiss = selectThreadDetailMeta(cacheMiss, beforeRead);
  expect(afterMiss.cacheRead).toBe(true);
  expect(afterMiss.hasDetail).toBe(false);
  expect(afterMiss.status).toBe("empty");
});

it("preserves meta object identity when only streamed thread data changes", () => {
  const first: EnvironmentThreadState = {
    ...EMPTY_ENVIRONMENT_THREAD_STATE,
    status: "live",
    data: Option.some({} as OrchestrationV2ThreadProjection),
  };
  const second: EnvironmentThreadState = {
    ...first,
    data: Option.some({} as OrchestrationV2ThreadProjection),
    sequence: 42,
  };

  const firstMeta = selectThreadDetailMeta(first, EMPTY_THREAD_DETAIL_META);
  const secondMeta = selectThreadDetailMeta(second, firstMeta);

  expect(firstMeta.hasDetail).toBe(true);
  expect(secondMeta).toBe(firstMeta);
});
