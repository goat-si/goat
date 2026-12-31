// The fake host for verification scenes (`?fake=<scene>`) and the browser prototype's demo mode. HostProvider loads this
// module with a dynamic import only when one of those is asked for, so a production page that talks to a real host never
// downloads or evaluates the fake host and its demo world (P4-C entry split; entryIsolation.test.ts keeps it that way).
import { HostClient } from "./client.ts";
import { localStorageOutbox, memoryStorage } from "./outbox.ts";
import { FakeHost } from "./fakeHost.ts";
import { seedDemoArtifactFleet, seedDemoArtifactGallery, seedDemoArtifactLibrary, seedDemoArtifactPartial, seedDemoArtifacts, seedDemoBotArtifact } from "./fakeArtifacts.ts";
import { FakeProviders, demoProviderEntries, firstRunProviderEntries, newMachineProviderEntries } from "./fakeProviders.ts";
import { demoArtifactFleetSnapshot, demoFleetSnapshot, demoLocalProjects, demoMachineBrowse, demoMachineOptions } from "./demoFleetMachines.ts";
import { demoFleetUsageMachines, demoFleetUsageSnapshot } from "./demoFleetUsage.ts";
import { demoForgePullRequests } from "./demoPullRequests.ts";
import { withWorkerGraph } from "./demoWorkerGraph.ts";
import { withManyThreads } from "./demoManyThreads.ts";
import { applyDemoPresets } from "./demoPresets.ts";
import { artifactLinksWorld } from "./demoArtifactLinks.ts";
import { linkParityWorld } from "./demoLinkParity.ts";
import { sideChatOpensWorld } from "./demoSideChatOpens.ts";
import { withSlackConversations } from "./demoSlackActivity.ts";
import { withOrchestration } from "./demoOrchestration.ts";
import { withQuoteReply } from "./demoQuoteReply.ts";
import { withWorkflow } from "./demoWorkflow.ts";
import { DEMO_NOW, demoWorld, withUnreadCompletion, withExploredReads, withInterruptedRun, withLongBotAnswer, withMinimapTurns, withHtmlRender, withLiveCommand, withLostHtmlRender, withNativeSubagents, withOmittedOutput, withPlanAndCompaction, withQueue, withRunningSubagents, withRichBlocks, withArtifactCalls, withBotFileLinks, withBotNoReply, withBotReplyGroup, withRemoteProjectScripts, withSurfaceUseChips, withWorktreeCleanup, withWorktreeHandoff, withWorktreeRestore, withCodexHooksNotice, REMOTE_SCRIPTS_MACHINE } from "./demoWorld.ts";
import type { HostContextValue } from "./HostProvider.tsx";

function agentScene(params: URLSearchParams) {
  return params.has("graph") ? withWorkerGraph(demoWorld()) : withNativeSubagents(demoWorld());
}

/** The fake host for `fakeScene` (a `?fake=` value), or the prototype demo when it is null. */
export function createDemoHost(params: URLSearchParams, fakeScene: string | null): HostContextValue {
  const scene = fakeScene ?? "demo";
  const world = scene === "worktree-restore" ? withWorktreeRestore(demoWorld()) : scene === "worktree-handoff" ? withWorktreeHandoff(demoWorld()) : scene === "worktree-cleanup" || scene === "worktree-cleanup-confirm" ? withWorktreeCleanup(demoWorld(), scene === "worktree-cleanup-confirm") : scene === "many-threads" ? withManyThreads(demoWorld(), Number(params.get("threads")) || 500) : scene === "1OXX-1" ? withQueue(demoWorld()) : scene === "v1-rows" ? withPlanAndCompaction(demoWorld()) : scene === "v1-interrupted" ? withInterruptedRun(demoWorld())
    : scene === "v1-toolcalls" ? withExploredReads(demoWorld()) : scene === "v1-minimap" ? withMinimapTurns(demoWorld()) : scene === "v1-inspector" ? withOmittedOutput(demoWorld()) : scene === "v1-live-output" ? withLiveCommand(demoWorld()) : scene === "v1-html-render" ? withHtmlRender(demoWorld()) : scene === "v1-html-lost" ? withLostHtmlRender(demoWorld()) : scene === "v1-3use-chips" ? withSurfaceUseChips(demoWorld())
    : scene === "v1-rich-blocks" || scene === "v1-rich-blocks-bot" ? withRichBlocks(demoWorld())
    : scene === "artifacts" || scene === "artifacts-gallery" || scene === "remote-checkpoints" ? withArtifactCalls(withRichBlocks(demoWorld()))
    : scene === "v1-workflow" ? withWorkflow(demoWorld(), "running") : scene === "v1-workflow-finished" ? withWorkflow(demoWorld(), "finished")
    : scene === "v1-workflow-interrupted" ? withWorkflow(demoWorld(), "interrupted")
    : scene === "agents-native" ? agentScene(params) : scene === "codex-hooks" ? withCodexHooksNotice(demoWorld())
    : scene === "bot-long-answer" ? withLongBotAnswer(demoWorld())
    : scene === "bot-reply-group" ? withBotReplyGroup(demoWorld())
    : scene === "bot-file-links" ? withBotFileLinks(demoWorld())
    : scene === "bot-file-links-remote" ? withBotFileLinks(demoWorld(), REMOTE_SCRIPTS_MACHINE)
    : scene === "side-chat-opens" ? sideChatOpensWorld()
    : scene === "artifact-links" ? artifactLinksWorld()
    : scene === "link-parity" ? linkParityWorld()
    : scene === "bot-no-reply" ? withBotNoReply(demoWorld())
    : scene === "quote-reply" || scene === "quote-reply-thread" ? withQuoteReply(demoWorld())
    : scene === "bot-slack-activity" ? withSlackConversations(demoWorld())
    : scene === "remote-project-scripts" ? withRemoteProjectScripts(demoWorld())
    : scene === "remote-project-scripts-outdated" ? withRemoteProjectScripts(demoWorld(), "outdated")
    : scene === "sidebar-sections" ? withUnreadCompletion(demoWorld())
    : scene === "agents-running" ? withRunningSubagents(demoWorld()) : demoWorld();
  // Scenes freeze the boards' clock so times read as on the boards; the prototype demo keeps real time.
  const frozen = fakeScene !== null;
  // Providers of Paper board 1PBB-2 (fakeProviders.ts); demo flows only, never a real provider.
  const nowIso = () => (frozen ? DEMO_NOW : new Date()).toISOString();
  const baseDemoEntries = demoProviderEntries(nowIso());
  const firstBaseEntry = baseDemoEntries[0];
  const providerEntries = scene === "2LEV-2"
    ? firstRunProviderEntries(nowIso())
    : scene === "new-machine"
      ? newMachineProviderEntries(nowIso())
      : scene === "aside-picker" && firstBaseEntry
        ? [
            ...baseDemoEntries,
            (() => {
              const { displayName: _baseDisplayName, ...baseAsideTemplate } = firstBaseEntry;
              return {
                ...baseAsideTemplate,
                instanceId: "aside",
                driver: "aside",
                enabled: true,
                config: ["apiToken"],
                setup: { canAuthenticate: false, canInstall: false },
                probe: {
                  installed: true,
                version: "0.1.0",
                cli: "present" as const,
                status: "ready" as const,
                binaryPath: "/Applications/GOAT 2.app/Contents/Resources/bin/aside-acp",
                auth: { status: "authenticated" as const, type: "remoteControl", label: "Opencodex" },
                providerSources: [
                  { id: "opencodex", label: "Opencodex", available: true },
                  { id: "aside", label: "Aside Free", status: "100%", remainingPercent: 100, available: true },
                  { id: "openai-codex", label: "ChatGPT", status: "Expired", available: false },
                ],
                models: [
                  {
                    slug: "opencodex/gpt-6.1-terra",
                    name: "GPT-6.1 Terra",
                    shortName: "GPT-6.1 Terra",
                    subProvider: "Opencodex",
                    isCustom: false,
                    isDefault: true,
                    capabilities: {
                      contextWindowTokens: 400_000,
                      supportsReasoning: true,
                      supportsFastMode: true,
                      optionDescriptors: [
                        {
                          type: "select" as const,
                          id: "thought_level",
                          label: "Thinking",
                          role: "reasoning" as const,
                          currentValue: "ultrabrowse",
                          options: [
                            { id: "low", label: "Low" },
                            { id: "medium", label: "Medium" },
                            { id: "high", label: "High", isDefault: true },
                            { id: "xhigh", label: "XHigh" },
                            { id: "ultrabrowse", label: "Ultrabrowse" },
                          ],
                        },
                        {
                          type: "select" as const,
                          id: "serviceTier",
                          label: "Speed",
                          currentValue: "ultrafast",
                          options: [
                            { id: "standard", label: "Standard", isDefault: true },
                            { id: "fast", label: "Fast" },
                            { id: "ultrafast", label: "Ultrafast" },
                          ],
                        },
                      ],
                    },
                  },
                  {
                    slug: "opencodex/gpt-5.4",
                    name: "GPT-5.4",
                    shortName: "GPT-5.4",
                    subProvider: "Opencodex",
                    isCustom: false,
                    capabilities: {
                      contextWindowTokens: 272_000,
                      supportsReasoning: true,
                      optionDescriptors: [
                        {
                          type: "select" as const,
                          id: "thought_level",
                          label: "Thinking",
                          role: "reasoning" as const,
                          currentValue: "high",
                          options: [
                            { id: "low", label: "Low" },
                            { id: "medium", label: "Medium" },
                            { id: "high", label: "High", isDefault: true },
                            { id: "ultrabrowse", label: "Ultrabrowse" },
                          ],
                        },
                        {
                          type: "select" as const,
                          id: "serviceTier",
                          label: "Speed",
                          currentValue: "standard",
                          options: [
                            { id: "standard", label: "Standard", isDefault: true },
                            { id: "fast", label: "Fast" },
                          ],
                        },
                      ],
                    },
                  },
                  {
                    slug: "aside/normal",
                    name: "Normal",
                    shortName: "Aside Normal",
                    subProvider: "Aside Free",
                    isCustom: false,
                    capabilities: {
                      contextWindowTokens: 200_000,
                      supportsReasoning: true,
                      optionDescriptors: [
                        {
                          type: "select" as const,
                          id: "thought_level",
                          label: "Thinking",
                          role: "reasoning" as const,
                          currentValue: "high",
                          options: [
                            { id: "low", label: "Low" },
                            { id: "medium", label: "Medium" },
                            { id: "high", label: "High", isDefault: true },
                            { id: "max", label: "Max" },
                            { id: "ultrabrowse", label: "Ultrabrowse" },
                          ],
                        },
                      ],
                    },
                  },
                  {
                    slug: "aside/instant",
                    name: "Instant",
                    shortName: "Aside Instant",
                    subProvider: "Aside Free",
                    isCustom: false,
                    capabilities: {
                      contextWindowTokens: 200_000,
                      supportsReasoning: true,
                      optionDescriptors: [
                        {
                          type: "select" as const,
                          id: "thought_level",
                          label: "Thinking",
                          role: "reasoning" as const,
                          currentValue: "low",
                          options: [
                            { id: "off", label: "Off" },
                            { id: "low", label: "Low", isDefault: true },
                            { id: "medium", label: "Medium" },
                          ],
                        },
                      ],
                    },
                  },
                ],
                checkedAt: nowIso(),
                catalogFreshness: "live" as const,
              },
              };
            })(),
          ]
        : demoProviderEntries(nowIso());
  world.providers = new FakeProviders(providerEntries, undefined, { now: nowIso });
  // The bots' machine answers its own model list: the bot chat's picker changes a bot there (e2e/bot-remote-model.spec.ts).
  if (scene === "bot-file-links-remote") world.machineOptions = { [REMOTE_SCRIPTS_MACHINE.nodeId]: { projects: [], providers: world.providers.entries.filter((p) => p.enabled), worktreeProjectIds: [] } };
  if (!world.projects && !world.projectsRefused && scene !== "12P-1" && scene !== "1N65-1") {
    world.projects = demoLocalProjects();
  }
  if (!world.forgePullRequests && scene !== "12P-1" && scene !== "1N65-1") {
    world.forgePullRequests = demoForgePullRequests(nowIso());
  }
  if (frozen && typeof window !== "undefined") (window as unknown as { __goat2FakeProviders?: FakeProviders }).__goat2FakeProviders = world.providers; // tests finish demo sign-ins
  const latency = Number(params.get("latency") ?? 0) || 0; // verification only: slow host replies
  // P15-6: one thread group across three machines and a person's section (the board and the sidebar sections).
  const orchestrationGroups = scene === "orchestration" ? withOrchestration(world) : null;
  const fake = new FakeHost(world, { connect: scene === "12P-1" || scene === "1N65-1" ? "never" : "open", latency, now: () => (frozen && scene !== "composer-attachments" ? DEMO_NOW : new Date()).toISOString() });
  if (scene === "composer-attachments") fake.enableComposerAttachments();
  if (orchestrationGroups) fake.serveThreadGroups(orchestrationGroups);
  if (scene === "disk-usage") fake.enableDiskUsageScene();
  if (scene === "pr-watch") {
    // The billing thread with an open pull request linked: the ≡ details card's PR popover offers Watch for changes.
    const pr = world.forgePullRequests?.items.find((item) => item.state === "open");
    if (pr) fake.linkDemoPullRequest("t-billing", pr);
  }
  if (scene === "storage-measure") {
    // Settings > Storage > GOAT folders (measure_storage): free space plus a measurement of the host's own folders.
    fake.setDiskUsageSceneLevel("ok");
    const gib = 1024 ** 3;
    const categories = { threads: Math.round(2.4 * gib), worktrees: Math.round(11.8 * gib), assets: Math.round(0.6 * gib), logs: 210 * 1024 ** 2, index: 96 * 1024 ** 2, voice_models: Math.round(1.5 * gib), caches: 340 * 1024 ** 2 };
    fake.serveStorageMeasurement({ status: "complete", categories, threads: {}, totalBytes: Object.values(categories).reduce((a, b) => a + b, 0), recoverableBytes: null });
    // Compact storage (compact_storage): one pass over the threads idle for a week.
    fake.serveStorageCompaction({
      dryRun: false, candidates: 42, threadsCompacted: 41, threadsSkipped: 1, threadsFailed: 0, remaining: 0,
      logBytesBefore: 610 * 1024 ** 2, logBytesAfter: 180 * 1024 ** 2, blobsPacked: 18_400, blobBytesPacked: Math.round(1.7 * gib),
      looseFilesRemoved: 18_400, looseBytesRemoved: Math.round(1.7 * gib), packBytes: 260 * 1024 ** 2,
    });
  }
  if (scene === "usage-fleet-offline") {
    // P3-2: the host's fleet usage feed keeps an offline machine's last readings on the Usage page. Usage ages its
    // readings by the real clock, so they are stamped from it too.
    const readAt = new Date();
    fake.showFleetSnapshot(demoFleetUsageSnapshot(readAt));
    fake.serveFleetUsage(demoFleetUsageMachines(readAt));
  }
  if (scene === "artifacts-fleet") {
    // ART-UX (e2e/artifacts.spec.ts): eight machines whose artifact lists arrive at different times, one never.
    seedDemoArtifactFleet(fake.enableArtifacts(), Date.parse(DEMO_NOW.toISOString()));
    fake.showFleetSnapshot(demoArtifactFleetSnapshot());
  }
  if (scene === "side-chat-opens" || scene === "link-parity" || scene === "artifact-links") seedDemoArtifacts(fake.enableArtifacts(), Date.parse(DEMO_NOW.toISOString()));
  if (scene === "artifacts") {
    // GOAT Artifacts P1-D (e2e/artifacts.spec.ts): the store on, a few artifacts here and one on Mac Studio.
    seedDemoArtifacts(fake.enableArtifacts(), Date.parse(DEMO_NOW.toISOString()));
    fake.showFleetSnapshot(demoFleetSnapshot());
  }
  // The Reviewer bot's study guide, opened from its chip in the bot chat (e2e/bot-panel-links.spec.ts).
  if (scene === "bot-file-links") seedDemoBotArtifact(fake.enableArtifacts(), Date.parse(DEMO_NOW.toISOString()));
  if (scene === "bot-file-links-remote") seedDemoBotArtifact(fake.enableArtifacts(), Date.parse(DEMO_NOW.toISOString()), REMOTE_SCRIPTS_MACHINE);
  if (scene === "artifacts-library") {
    // The artifact library at its full size (e2e/artifacts-library.spec.ts).
    seedDemoArtifactLibrary(fake.enableArtifacts(), Date.parse(DEMO_NOW.toISOString()));
    fake.showFleetSnapshot(demoFleetSnapshot());
  }
  if (scene === "artifacts-partial") {
    seedDemoArtifactPartial(fake.enableArtifacts(), Date.parse(DEMO_NOW.toISOString()));
    fake.showFleetSnapshot(demoArtifactFleetSnapshot());
  }
  if (scene === "artifacts-gallery") {
    // Artifact viewer polish (e2e/artifacts-viewer-polish.spec.ts): every kind, each with an older version to compare.
    seedDemoArtifactGallery(fake.enableArtifacts(), Date.parse(DEMO_NOW.toISOString()));
    fake.showFleetSnapshot(demoFleetSnapshot());
  }
  if (scene === "worktree-inventory" || scene === "worktree-inventory-no-remove") fake.enableWorktreeInventoryScene(scene === "worktree-inventory");
  // Checkpoint Restore/Undo and Fork in a new worktree on Mac Studio's thread (PR #4611 evidence): the host forwards them.
  if (scene === "remote-checkpoints") {
    fake.serveRemoteCheckpoints();
    fake.showFleetSnapshot(demoFleetSnapshot());
  }
  if (scene === "memory" || scene === "memory-conflict" || scene === "memory-full" || scene === "memory-sync-degraded") fake.enableMemoryScene(scene);
  if (scene === "proactive") fake.enableProactiveScene();
  if (scene === "bot-channels" || scene === "settings-channels") fake.enableBotChannelsScene();
  if (scene === "codex-hooks") fake.enableCodexHooksScene();
  if (scene === "machine-picker") {
    // A fleet of several machines for the new thread's Run on picker (dev web build screenshots, e2e).
    fake.showFleetSnapshot(demoFleetSnapshot());
    world.machineOptions = demoMachineOptions(demoProviderEntries(nowIso()).filter((entry) => entry.enabled));
    world.machineBrowse = demoMachineBrowse();
    world.projects = demoLocalProjects();
  }
  if (scene === "account-join-dock") {
    fake.serveAccountJoinApprovals([
      {
        id: "8D65 E213",
        fingerprint: "8D65 E213 933E 02A1 9FE0 DB66 27B6 B56F D00D 487D",
        name: "MacBook Pro (Work)",
        nodeId: "node_demo_macbook_pro_001",
        email: "owner@trygoat.ai",
        requestedAt: DEMO_NOW.toISOString(),
        expiresAt: new Date(DEMO_NOW.getTime() + 24 * 60 * 60 * 1000).toISOString(),
      },
    ]);
  }
  if (frozen && typeof window !== "undefined") (window as unknown as { __goat2Fake?: FakeHost }).__goat2Fake = fake; // tests count frames
  // #4675: `demo=` presets put the host into hook states by navigation alone (GOAT's built-in tab); a bad list throws.
  applyDemoPresets(fake, params.get("demo"), fakeScene);
  // 12P-1 is a cold start: the host is not up yet, the UI draws the last session's cache.
  const cache = scene === "12P-1" || scene === "1N65-1" ? {
    load: () => ({ cards: Object.fromEntries(Object.values(world.threads).map((t) => [t.card.id, t.card])), bots: Object.fromEntries(world.bots.map((b) => [b.botId, b])), lines: scene === "12P-1" ? { "t-reviewer": world.threads["t-reviewer"]?.lines ?? [] } : {} }),
    save: () => {},
  } : null;
  const client = new HostClient(fake, { outbox: frozen ? memoryStorage() : localStorageOutbox("goat2.demo.outbox.v1"), cache, demo: scene });
  return { client, rawTransport: fake, now: frozen ? () => DEMO_NOW : () => new Date(), desktop: false, build: null };
}
