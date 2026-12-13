import assert from "node:assert/strict";
import { test } from "node:test";
import {
  evaluateUpdateReadiness,
  readUpdateReadiness,
  registerUpdateReadinessSources,
} from "./updateReadinessGate.ts";

test("an open window is not a TCC guide or a prompt", () => {
  assert.deepEqual(
    evaluateUpdateReadiness({ permissionGuideOpen: false, promptPending: false, rendererBlocked: false }),
    { ready: true },
  );
});

test("the guide, a pending prompt and a crashed renderer each block", () => {
  assert.equal(evaluateUpdateReadiness({ permissionGuideOpen: true, promptPending: false, rendererBlocked: false }).reason, "tcc-permission-guide-open");
  assert.equal(evaluateUpdateReadiness({ permissionGuideOpen: false, promptPending: true, rendererBlocked: false }).reason, "prompt-modal-open");
  assert.equal(evaluateUpdateReadiness({ permissionGuideOpen: false, promptPending: false, rendererBlocked: true }).reason, "renderer-unresponsive");
});

test("registered sources are read, and an empty registration stays ready", () => {
  registerUpdateReadinessSources({
    permissionGuideOpen: () => false,
    promptPendingCount: () => 2,
    rendererBlocked: () => false,
  });
  try {
    assert.equal(readUpdateReadiness().reason, "prompt-modal-open");
  } finally {
    registerUpdateReadinessSources({});
  }
  assert.equal(readUpdateReadiness().ready, true);
});
