// @vitest-environment jsdom
import { projectTurnItem } from "../../../../../packages/v1/client-runtime/src/goat2/threadProjection";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import type { OrchestrationV2TurnItem } from "@goat/contracts";
import { expect, it, vi } from "vite-plus/test";
import { buildThreadFeed } from "../../lib/threadActivity";
import { assistantMessage, projected, userMessage } from "../../lib/threadActivity.testkit";
const mocks = vi.hoisted(() => ({ navigate: vi.fn() }));
vi.mock("react-native", () => ({ View: ({ children }: { children?: ReactNode }) => <div>{children}</div>, Pressable: ({ children, onPress, testID }: { children?: ReactNode; onPress: () => void; testID: string }) => <button data-testid={testID} onClick={onPress}>{children}</button> }));
vi.mock("@react-navigation/native", () => ({ useNavigation: () => ({ navigate: mocks.navigate }) }));
vi.mock("../../components/ui/AppText", () => ({ AppText: ({ children }: { children?: ReactNode }) => <span>{children}</span> }));
vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (text: string) => text }));
vi.mock("../../state/queries", () => ({ useTurnItemDetail: () => ({}) }));
vi.mock("../../state/workspace", () => ({ useWorkspaceState: () => ({ environments: [{ environmentId: "env", environmentLabel: "Mac" }] }) }));
import { collectFeedTurnArtifacts } from "./turnArtifactCards.logic";
import { TurnArtifactCards, TurnArtifactsContext } from "./turnArtifactCards";

it("collects a turn's created and updated artifacts from folded work and keeps the newest version", () => {
  const at = "2026-12-05T08:00:00.000Z";
  const raw = (id: string, ordinal: number, body: Record<string, unknown>) => projectTurnItem({
    id, threadId: "thread-1", runId: "run-1", providerThreadId: null, providerTurnId: null, nativeItemRef: null,
    parentItemId: null, ordinal, status: "completed", title: null, startedAt: at, completedAt: at, updatedAt: at, ...body,
  } as never) as OrchestrationV2TurnItem;
  const item = (version: number) => raw("tool-" + version, version, {
    type: "dynamic_tool", toolName: version === 1 ? "mcp__goat__goat_artifact_create" : "mcp__goat__goat_artifact_update",
    input: {}, outputOmitted: true, outputMeta: { artifact: { artifactId: "art_a1", title: "Plan", kind: "markdown", version } },
  });
  const feed = buildThreadFeed([projected(userMessage(), 0), projected(item(1), 1), projected(item(2), 2), projected(assistantMessage(), 3)]);
  expect(collectFeedTurnArtifacts(feed).get("run-1")).toMatchObject([{ artifactId: "art_a1", title: "Plan", version: 2 }]);
});

it("opens the version named by the rendered thread chip", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const host = document.createElement("div"); const root = createRoot(host);
  const targets = new Map([["run-1", [{ key: "art_a1", artifactId: "art_a1", title: "Plan", version: 2 }]]]);
  await act(async () => root.render(<TurnArtifactsContext value={targets}><TurnArtifactCards runId={"run-1" as never} environmentId={"env" as never} threadId={"thread" as never} /></TurnArtifactsContext>));
  await act(async () => { await import("./TurnArtifactChip"); });
  await act(async () => (host.querySelector('[data-testid="thread-artifact-art_a1"]') as HTMLElement).click());
  expect(mocks.navigate).toHaveBeenCalledWith("ArtifactViewer", { environmentId: "env", machineLabel: "Mac", artifactId: "art_a1", version: 2 });
  act(() => root.unmount());
});
