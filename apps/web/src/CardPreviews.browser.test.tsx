import { SummaryPreview } from "./CardPreview";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { RoutineCreationCard, RoutinesSettingsMain, type RoutineEntry, type RoutinesStorePort } from "./settings/RoutinesSettingsPage";
import { ProjectScriptsCard } from "./settings/projects/ProjectScriptsCard";
import { SecretRowCard } from "./settings/secrets/SecretRowCard";
import { getSecretsCopy } from "./settings/secrets/copy";
import { MobileLiteWorkspace } from "./hosted/MobileLiteWorkspace";
import { setWebLocaleForTest } from "./i18n/index";
import { ProactiveBriefingCard } from "./bot-home/ProactiveBriefingCard";
import { SkillsMcpSettingsScreen } from "./SkillsMcpSettingsScreen";
import { OrchestrationBoard } from "./orchestration/OrchestrationBoard";
import { demoWorld } from "./host/demoWorld";
import { withOrchestration } from "./host/demoOrchestration";
import { threadKey } from "@goat2/client";
import { PullRequestReviewContext } from "./components/pullRequest/PullRequestReviewContext";
import { PullRequestReviewForm } from "./components/pullRequest/PullRequestReviewForm";
import { PullRequestStaleReviewComments } from "./components/pullRequest/PullRequestStaleReviewComments";
import { V1I18n } from "./i18n";
import { RoutinesMode } from "./settings/routines/RoutinesMode";
import "./app.css";
import "./lift-entry.css";

import { HostProvider } from "./host/HostProvider";
import { HostClient } from "./host/client";
import { FakeHost } from "./host/fakeHost";
import { memoryStorage } from "./host/outbox";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const now = "2026-12-15T08:00:00Z";
const prompt = [
  "Prepare the morning handoff for the team. Start with anything that needs a decision today.",
  "Review the changes since yesterday and group them by project.",
  "Include the owner and a link to the original discussion when available.",
  ...Array.from({ length: 24 }, (_, i) =>
    `For milestone ${i + 1}, list the open questions, recent changes and next steps. Skip completed work unless it affects the launch.`),
  "End with the next scheduled check-in.",
].join("\n");
const token = "x".repeat(900);
const routine: RoutineEntry = {
  id: "morning", title: "Morning handoff", enabled: true, prompt,
  schedule: { type: "fixed_time", timeOfDay: "09:00" },
  nextRunAt: "2026-12-16T08:00:00Z", lastRunAt: now, lastRunStatus: "succeeded",
  lastRunError: null, lastRunThreadId: null, notificationPolicy: "important_updates",
  projectTitle: "Launch", createdBy: "user", createdByThreadId: null,
  createdByThreadTitle: null, createdAt: now, boundThreadId: "main",
};

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.documentElement.classList.remove("dark");
  document.documentElement.style.colorScheme = "";
  setWebLocaleForTest(null);
});

async function mount(node: ReactNode, theme = "light", width = 960) {
  await page.viewport(width, 870);
  document.documentElement.classList.toggle("dark", theme === "dark");
  document.documentElement.style.colorScheme = theme;
  setWebLocaleForTest("en");
  const host = document.createElement("div");
  host.style.cssText = "display:flex;flex-direction:column;height:100vh;background:var(--surface-well);color:var(--fg-primary);font-family:var(--font-sans)";
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => { act(() => root.unmount()); host.remove(); });
  await act(async () => root.render(node));
  await document.fonts.ready;
  return host;
}

async function verifyPreview(host: ParentNode, content: string, expanded?: () => Promise<void>) {
  const body = [...host.querySelectorAll<HTMLElement>("[data-card-preview]")].find(el => el.textContent === content);
  expect(body, content.slice(0, 20)).toBeDefined();
  if (!body) throw new Error("Missing preview");
  const button = host.querySelector<HTMLButtonElement>(`button[aria-controls="${body.id}"]`);
  expect(button?.textContent).toBe("Show more");
  if (!button) throw new Error("Missing disclosure");
  const height = body.clientHeight;
  expect(height).toBeGreaterThan(0);
  expect(height).toBeLessThanOrEqual(3 * parseFloat(getComputedStyle(body).lineHeight) + 1);
  expect(body.scrollHeight).toBeGreaterThan(height);
  expect(body.scrollWidth).toBeLessThanOrEqual(body.clientWidth + 1);
  await act(async () => userEvent.click(button));
  expect(button.getAttribute("aria-expanded")).toBe("true");
  expect(button.textContent).toBe("Show less");
  expect(body.clientHeight).toBeGreaterThan(height);
  body.scrollTop = body.scrollHeight;
  expect(body.scrollHeight - body.scrollTop).toBeLessThanOrEqual(body.clientHeight + 1);
  expect(body.scrollWidth).toBeLessThanOrEqual(body.clientWidth + 1);
  if (expanded) { body.scrollTop = 0; await expanded(); }
  await act(async () => userEvent.click(button));
  expect(button.getAttribute("aria-expanded")).toBe("false");
  expect(body.clientHeight).toBe(height);
  expect(body.scrollTop).toBe(0);
}

for (const theme of ["light", "dark"]) {
  it(`bounds the active routine list and exposes its full prompt in ${theme}`, async () => {
    const routines = [
      { ...routine, id: "paused", title: "Weekly release notes", enabled: false },
      routine,
      { ...routine, id: "review", title: "Review queue", prompt: "Summarize outstanding reviews and flag anything waiting on the team.", schedule: { type: "interval" as const, everyMs: 3600000 } },
      { ...routine, id: "digest", title: "Evening digest", prompt: "List completed work, upcoming deadlines and blockers.", schedule: { type: "fixed_time" as const, timeOfDay: "18:00" } },
    ];
    const store: RoutinesStorePort = {
      listRoutines: async () => ({ ok: true, routines }),
      createRoutine: vi.fn(), updateRoutine: vi.fn(), setRoutineEnabled: vi.fn(),
      runRoutineNow: vi.fn(), deleteRoutine: vi.fn(),
    };
    const host = await mount(<RoutinesSettingsMain store={store} bots={[{ botId: "main", name: "Team assistant", threadId: "main" }]} />, theme);
    const main = host.querySelector("main")!;
    const shot = async (state: string) => {
      main.scrollTop = 0;
      await page.screenshot({ element: host, path: `../../../.vitest/routines-${state}-${theme}.png` });
    };
    await shot("list");
    expect(host.querySelector("[data-routine-row=paused]")).toBeNull();
    const card = host.querySelector<HTMLElement>("[data-routine-row=morning]")!;
    // Bounded prompt + collapsed B-10 pre-check bar stays well below an unbounded 24-line prompt (>700px).
    expect(card.offsetHeight).toBeLessThan(345);
    expect(host.querySelector("[data-routine-row=review] .card-preview [aria-expanded]")).toBeNull();
    expect(host.querySelector('[data-routine-row=review] [data-gate-script-section=review] button[aria-expanded="false"]')).not.toBeNull();
    await verifyPreview(card, prompt, () => shot("expanded"));
    await page.viewport(768, 870);
    expect(main.scrollWidth).toBe(main.clientWidth);
    expect(card.offsetHeight).toBeLessThan(375);
  });

  it(`bounds project commands and secret descriptions in ${theme}`, async () => {
    const previewUrl = "https://example.invalid/" + token;
    const command = Array.from({length: 17}, (_, i) => `pnpm --filter workspace-${i + 1} test`).join(" && ");
    const host = await mount(<div style={{padding: 24, display: "grid", gap: 16}}>
      <ProjectScriptsCard project={{ id: "demo", title: "Launch", workspaceRoot: "/demo", defaultModelSelection: null, createdAt: now, updatedAt: now, deletedAt: null, scripts: [
        { id: "test", name: "Check workspaces", command, previewUrl, icon: "test", runOnWorktreeCreate: false },
      ] }} allScriptIds={["test"]} busy={false} onSaveScripts={vi.fn()} onSaveRepositoryActions={vi.fn()} />
      <SecretRowCard entry={{ id: "example", name: "EXAMPLE", scope: "global", source: "local_vault", createdAt: now, description: prompt }}
        copy={getSecretsCopy("en")} locale="en" onRotate={vi.fn()} onRevoke={vi.fn()} />
    </div>, theme, 720);
    await page.screenshot({ element: host, path: `../../../.vitest/settings-previews-${theme}.png` });
    await verifyPreview(host, command);
    await verifyPreview(host, "Preview: " + previewUrl);
    await verifyPreview(host, prompt);
  });
}

it("retains literal lines and offers the source of a short Markdown link", async () => {
  const literal = "check || stop\n2 ** 3\n__dirname\ngoat_thread_send";
  const link = "[보고서](https://example.org/report)";
  const host = await mount(<><SummaryPreview text={literal} /><SummaryPreview text={link} /></>);
  const [lines, report] = host.querySelectorAll("[data-card-preview]");
  expect(lines?.textContent).toBe(literal);
  expect(report?.textContent).toBe("보고서");
  await act(async () => userEvent.click(host.querySelector<HTMLButtonElement>(`button[aria-controls="${report?.id}"]`)!));
  expect(report?.textContent).toBe(link);
});

it("keeps a long Markdown summary readable beyond the preview prefix", async () => {
  const source = "**확인** [PR](url) " + token;
  const host = await mount(<SummaryPreview text={source} />);
  const body = host.querySelector("[data-card-preview]")!;
  expect(body.textContent).toMatch(/^확인 PR x+/);
  const toggle = host.querySelector("button")!;
  await act(async () => userEvent.click(toggle));
  expect(body.textContent).toBe(source);
  await act(async () => userEvent.click(toggle));
  expect(body.textContent).toMatch(/^확인 PR x+/);
});

it("wraps unbroken text in a creation card and hosted thread preview without nested buttons", async () => {
  const host = await mount(<>
    <RoutineCreationCard routine={{...routine, prompt: token}} />
    <MobileLiteWorkspace path="local" relayHost="" activeNodeId={null} hosts={[]} approvals={[]}
      threads={[{ threadId: "draft", title: "Notes", preview: prompt, hostName: "Demo", updatedLabel: "Now", status: "idle" }]} />
  </>, "light", 480);
  await verifyPreview(host, token);
  await verifyPreview(host, prompt);
  expect(host.querySelector("button button")).toBeNull();
  const selection = host.querySelector("[data-hosted-mobile-thread]");
  expect(selection?.getAttribute("aria-pressed")).toBe("true");
});

it("bounds webhook metadata and errors independently of the prompt", async () => {
  const url = "https://example.invalid/" + token;
  const maskedUrl = "https://example.invalid/••••••••xxxx";
  const entry: RoutineEntry = { ...routine, title: "Title " + token, projectTitle: "Project " + token, schedule: {type: "webhook", webhookUrl: url, signatureHeader: token}, lastRunStatus: "failed", lastRunError: prompt + " failed" };
  const store: RoutinesStorePort = {
    listRoutines: async () => ({ok: true, routines: [entry, {...entry, id: "offline", schedule: {type: "webhook", webhookUrlUnavailableReason: token + " missing"}}]}),
    createRoutine: vi.fn(), updateRoutine: vi.fn(), setRoutineEnabled: vi.fn(),
    runRoutineNow: vi.fn(), deleteRoutine: vi.fn(),
  };
  const host = await mount(<RoutinesSettingsMain store={store} />, "light", 480);
  const first = host.querySelector<HTMLElement>("[data-routine-row=morning]")!;
  // Secret URL path token stays masked in the DOM (never leaks the raw secret URL).
  const urlField = first.querySelector<HTMLElement>("[data-webhook-url=morning]")!;
  expect(urlField.textContent).toBe(maskedUrl);
  expect(first.textContent).not.toContain(url);
  expect(urlField.scrollWidth).toBeLessThanOrEqual(urlField.clientWidth + 1);
  for (const value of [prompt + " failed", token, "Title " + token, "Project " + token]) await verifyPreview(first, value);
  await verifyPreview(host, token + " missing");
  expect(first.scrollWidth).toBe(first.clientWidth);
});

class PreviewHost extends FakeHost {
  seed() {
    this.enableProactiveScene();
    this.proactiveStore.briefings = this.proactiveStore.briefings.map(briefing => ({
      ...briefing, summary: prompt, items: briefing.items.slice(0, 1).map(item => ({ ...item, summary: token })),
    }));
    this.settings = { ...this.settings, mcpServers: {
      demo: { transport: "stdio", command: token, args: [], env: {}, enabled: true },
    }};
    this.globalSkills = [
      {name: "goat:release", scope: "goat", enabled: true, path: "/release", description: prompt},
      {name: "goat:notes", scope: "goat", enabled: true, path: "/" + token},
    ];
  }
}

async function mountConnected(child: ReactNode) {
  const fake = new PreviewHost(demoWorld(), {connect: "open", latency: 0, now: () => now});
  fake.seed();
  const client = new HostClient(fake, {outbox: memoryStorage(), cache: null, demo: "test"});
  const host = await mount(<HostProvider value={{ client, now: () => new Date(now), desktop: false, build: null }}>
    <V1I18n>{child}</V1I18n>
  </HostProvider>);
  cleanups.push(() => client.close());
  await expect.poll(() => host.textContent).toContain(prompt);
  return host;
}

it("bounds a briefing and each item", async () => {
  const host = await mountConnected(<ProactiveBriefingCard onOpenThread={vi.fn()} />);
  await page.screenshot({element: host, path: "../../../.vitest/briefing.png"});
  await verifyPreview(host, prompt);
  await verifyPreview(host, token);
});

it("bounds the displayed command, skill description and path fallback", async () => {
  const host = await mountConnected(<div data-v1=""><SkillsMcpSettingsScreen /></div>);
  const skills = host.querySelector<HTMLElement>("#global-skills")!;
  await page.screenshot({element: skills, path: "../../../.vitest/skills.png"});
  const mcpDetailsToggle = host.querySelector<HTMLButtonElement>("[data-mcp-server-details-toggle]");
  expect(mcpDetailsToggle).not.toBeNull();
  await act(async () => userEvent.click(mcpDetailsToggle!));
  await verifyPreview(host, token);
  await verifyPreview(host, prompt);
  await verifyPreview(host, "/" + token);
});

it("bounds the board member's needs-you summary", async () => {
  const world = demoWorld();
  const [group] = withOrchestration(world);
  const cards = Object.fromEntries(Object.values(world.threads).map(({card}) => [
    threadKey(card.id, card.machine ?? null),
    card.needsYou ? { ...card, needsYou: {...card.needsYou, summary: prompt} } : card,
  ]));
  const client = { watchThreadGroups: () => () => {}, subscribe: () => () => {},
    getSnapshot: () => ({state: {cards}}), changeOrchestration: vi.fn(), command: vi.fn() };
  await mount(<V1I18n><OrchestrationBoard group={group!} cards={cards} client={client}
    onClose={vi.fn()} onOpenThread={vi.fn()} onError={vi.fn()} /></V1I18n>);
  await verifyPreview(document, prompt);
});

it("keeps review recovery actions outside independent draft disclosures", async () => {
  const revision = {baseSha: "abc", headSha: "def"};
  const comment = {id: "1", sourceRevision: revision, path: "file.ts", position: {kind: "added" as const, newLine: 1}, body: prompt};
  const host = await mount(<V1I18n><div data-v1="">
    <PullRequestReviewContext.Provider value={{
      revision, canInline: false, canRange: false, pending: false, blocked: true, verdicts: [],
      canRecover: true, canSubmitReview: false, comments: [comment], stale: [{...comment, body: token}],
      working: {...comment, body: prompt + " working"}, staleWorking: [{...comment, body: prompt + " stale"}],
      staleSummaries: [{revision, body: prompt + " summary"}], draftsAllowed: false, summary: "",
      requestChangesSummaryRequired: false, error: null, add: vi.fn(), edit: vi.fn(), remove: vi.fn(),
      setSummary: vi.fn(), setWorking: vi.fn(), move: vi.fn(), discardSummary: vi.fn(), submit: vi.fn(),
    }}>
      <PullRequestReviewForm onSubmitted={vi.fn()} />
    </PullRequestReviewContext.Provider>
    <PullRequestStaleReviewComments comments={[{...comment, body: prompt + " move"}]}
      moving={false} canMove onMove={vi.fn()} onCancel={vi.fn()} />
  </div></V1I18n>);
  for (const suffix of ["", " working", " stale", " summary", " move"]) await verifyPreview(host, prompt + suffix);
  await verifyPreview(host, token);
});

it("keeps the sidebar and segments in sync after pausing the last active detail", async () => {
  const setRoutineEnabled = vi.fn(async (_id: string, enabled: boolean) =>
    ({ok: true as const, routine: {...routine, enabled}}));
  const store: RoutinesStorePort = {
    listRoutines: async () => ({ok: true, routines: [routine]}),
    createRoutine: vi.fn(), updateRoutine: vi.fn(), setRoutineEnabled,
    runRoutineNow: vi.fn(), deleteRoutine: vi.fn(),
  };
  const host = await mount(<RoutinesMode top={null} rail={null} store={store} />, "dark", 768);
  const click = (selector: string) => act(async () =>
    userEvent.click(host.querySelector<HTMLButtonElement>(selector)!));
  await page.screenshot({element: host, path: "../../../.vitest/routines-rail.png"});
  await click("[data-routine-sidebar-item]");
  expect(host.querySelector("[data-routines-detail-view]")).not.toBeNull();
  await click('[role="switch"]');
  expect(setRoutineEnabled).toHaveBeenCalledWith("morning", false);
  expect(host.querySelector("[data-routines-detail-view]")).toBeNull();
  await page.screenshot({element: host, path: "../../../.vitest/routines-empty-active.png"});
  await click("[data-view-paused]");
  expect(host.querySelector('[data-routines-sidebar-filter="paused"]')?.getAttribute("aria-selected")).toBe("true");
  expect(host.querySelector("[data-routine-row]")).not.toBeNull();
  expect(host.querySelector("[data-routines-detail-view]")).toBeNull();
  await click("[data-routine-sidebar-item]");
  await click("[data-routines-back-to-all]");
  expect(host.querySelector('[data-routine-filter="all"]')?.getAttribute("aria-pressed")).toBe("true");
});

it("remeasures wrapped text when resizing and collapsing", async () => {
  const initial = "Daily handoff and review. ".repeat(6);
  const host = await mount(<RoutineCreationCard routine={{...routine, prompt: initial}} />);
  const card = host.querySelector<HTMLElement>("[data-routine-creation-card]")!;
  const toggle = () => card.querySelector<HTMLButtonElement>("button[aria-controls]");
  expect(toggle()).toBeNull();
  await page.viewport(320, 700);
  await expect.poll(toggle).not.toBeNull();
  await act(async () => userEvent.click(toggle()!));
  expect(toggle()?.getAttribute("aria-expanded")).toBe("true");
  await page.viewport(960, 700);
  await act(async () => userEvent.click(toggle()!));
  await expect.poll(toggle).toBeNull();
});
