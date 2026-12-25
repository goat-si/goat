// Selected rows, provider and inbox rows, pinned bots, the bot home's box and code blocks follow the person's corner
// setting (DESIGN.md §2.3), and with normal corners each keeps the exact corner it was designed with.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import type { HostSettings } from "@goat2/contracts-rs";
import { BotSidebar } from "../bot-home/BotSidebar.tsx";
import { ConnectHub } from "../bot-home/ConnectHub.tsx";
import ChatMarkdown from "../components/ChatMarkdown.tsx";
import { Checkbox } from "../components/ui/checkbox.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { FleetSidebar } from "../fleet/FleetScreen.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { blankCard, FakeHost } from "../host/fakeHost.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { HostProvider, type HostContextValue } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import type { BotRowData } from "../host/store.ts";
import { InboxScreen } from "../inbox/InboxScreen.tsx";
import { setGoat2InboxSource } from "../inbox/source.ts";
import { ProvidersProvider } from "../providers/context.tsx";
import type { HostProviderPort } from "../providers/hostProviderPort.ts";
import { ProvidersMode } from "../providers/ProvidersMode.tsx";
import type { ServerProviderEntry } from "../providers/wire.ts";
import { PullsSidebar } from "../pulls/PullsSidebar.tsx";
import { DEFAULT_HOST_SETTINGS } from "../settings/scopedHostSettings.ts";
import { DEFAULT_UI } from "../ui-state/uiState.ts";
import { UsageSidebar } from "../usage/UsageSidebar.tsx";
import { V1Boundary } from "../V1Boundary.tsx";
import { SetupRefusalCard } from "../worktree/SetupRefusalCard.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = () => new Date("2026-12-24T00:00:00Z");
const noop = () => {};
type Corners = readonly [sharp: number, normal: number, soft: number];
/** Literals before the setting reached these surfaces, so the normal value of each is the one people already see. */
const EIGHT: Corners = [2, 8, 10];
const CONTROL: Corners = [4, 10, 12];
const ROW: Corners = [6, 12, 14];
const CARD: Corners = [8, 16, 20];
const MARK: Corners = [2, 6, 8];
const FOUR: Corners = [0, 4, 6];

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setGoat2InboxSource(null);
  document.documentElement.removeAttribute("data-corner-radius");
});

async function mount(content: ReactNode): Promise<HTMLElement> {
  await page.viewport(1200, 860);
  const fake = new FakeHost(demoWorld());
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
  client.decisionFreeText = () => true;
  const host = document.createElement("div");
  host.dataset.v1 = "";
  host.style.cssText = "display:flex;width:1100px;height:800px";
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => {
    act(() => root.unmount());
    client.close();
    fake.close();
    host.remove();
  });
  await act(async () => root.render(<HostProvider value={{ client, desktop: false, build: null, now: NOW }}>{content}</HostProvider>));
  return host;
}

function cornersOf(node: Element): number[] {
  return (["sharp", null, "soft"] as const).map((setting) => {
    if (setting === null) document.documentElement.removeAttribute("data-corner-radius");
    else document.documentElement.setAttribute("data-corner-radius", setting);
    return parseFloat(getComputedStyle(node).borderTopLeftRadius);
  });
}

async function expectCorners(host: HTMLElement, surfaces: Readonly<Record<string, Corners>>) {
  for (const [selector, corners] of Object.entries(surfaces)) {
    await expect.poll(() => host.querySelector(selector), { message: selector }).not.toBeNull();
    expect.soft(cornersOf(host.querySelector(selector)!), selector + " at sharp, normal and soft").toEqual([...corners]);
  }
}

it("moves the bot sidebar's pinned bots, rows, search and Computers and Channels box", async () => {
  const bot = (botId: string, name: string, role: BotRowData["role"] = "member"): BotRowData =>
    ({ botId, threadId: null, name, purpose: "", face: null, role, state: "idle", line: "Ready", updatedAt: null, card: null });
  const hub = (
    <ConnectHub computers={{ kind: "ready", online: 2, total: 3 }} slack={{ kind: "offline" }} onOpenComputers={noop} onOpenChannels={noop} />
  );
  const host = await mount(
    <BotSidebar rows={[bot("main", "GOAT", "main"), bot("scout", "Scout"), bot("ops", "Ops")]} ui={{ ...DEFAULT_UI, mode: "bots", botId: "scout", pinned: ["main"] }}
      setUi={noop} connection="open" onNewBot={noop} onOpenPalette={noop} connectHub={hub} />,
  );
  await expectCorners(host, {
    '[data-tile="main"]': ROW,
    '[data-bot-row][aria-current]': ROW,
    "[data-bot-row]:not([aria-current])": ROW,
    "[data-connect-hub] .bh-card": CARD,
    ".bh-header-search": MARK,
  });
});

it("moves the provider rows and search", async () => {
  const entries = demoProviderEntries("2026-12-24T00:00:00.000Z") as ServerProviderEntry[];
  const port = {
    subscribe: (listener: (list: ServerProviderEntry[]) => void) => { listener(entries); return noop; },
    onRefused: () => noop, watchState: () => noop, call: async () => ({}),
  } as unknown as HostProviderPort;
  const settings: HostSettings = { ...DEFAULT_HOST_SETTINGS, providerOrder: [] };
  const client = { setDocumentHidden: noop, watchSettings: (cb: (value: HostSettings | null) => void) => { cb(settings); return noop; }, updateSettings: async () => ({ ok: true }) };
  const host = await mount(
    <HostProvider value={{ client, now: NOW } as unknown as HostContextValue}>
      <ProvidersProvider port={port}>
        <ProvidersMode ui={{ ...DEFAULT_UI, mode: "settings" }} setUi={noop} top={null} rail={null} nav={null} />
      </ProvidersProvider>
    </HostProvider>,
  );
  await expectCorners(host, { '[data-provider-row][aria-current="page"]': EIGHT, '[data-provider-row]:not([aria-current])': EIGHT });
});

it("moves the inbox rows, options and search", async () => {
  const at = "2026-12-24T00:00:00Z";
  const options = [{ id: "a", label: "Option A", consequence: "Keep 30 days." }, { id: "b", label: "Option B", consequence: "Keep 90 days." }];
  const open = { type: "request.opened", requestId: "req", runId: "run-1", itemId: null, kind: "decision", summary: "Choose a policy", context: "How long archives stay.", requiredProfile: "owner", recommended: "a", options, at };
  setGoat2InboxSource({
    connected: true,
    waiting: ["t"],
    cards: { t: { ...blankCard("t", "thread", "Archive policy", at, { botId: null, parent: null, model: "m", cwd: "/tmp" }), status: "needs_you", openAsks: 1 } },
    threads: { t: { open: [open as never], items: {}, caughtUp: true } },
    inbox: { loaded: true, unavailable: null, items: [{
      id: "decision:t:req", source: "decision", kind: "decision", counted: true, dock: { threadId: "t", requestId: "req" }, from: { threadId: "t", threadTitle: "Archive policy" },
      title: open.summary, context: open.context, options, recommended: "a", expiresAt: null, status: "open", answer: null, answeredBy: null, createdAt: at, updatedAt: at, humanRequired: true, routedTo: "person",
    }] },
  } as unknown as NonNullable<Parameters<typeof setGoat2InboxSource>[0]>);
  const host = await mount(<InboxScreen onOpenThread={noop} />);
  await expectCorners(host, { ".goat2-inbox-row": CONTROL, ".goat2-inbox-option": CONTROL, ".goat2-inbox-search": MARK });
});

it("moves the selected rows of the fleet, usage and pull request sidebars", async () => {
  const host = await mount(
    <>
      <FleetSidebar snapshot={null} live selectedMachineId={null} onSelectMachine={noop} onOpenSettings={noop} />
      <UsageSidebar tab="remaining" onTabChange={noop} providers={[{ kind: "codex", driver: "codex", label: "Codex", accountCount: 2, machineCount: 8, setUp: true }]}
        selectedProvider={null} onSelectProvider={noop} machines={[]} selectedMachineId={null} onSelectMachine={noop} onOpenProviderSettings={noop} />
      <PullsSidebar searchQuery="" activeStatus="all-open" selectedProjectId="" projects={[]} projectsUnavailable={null} searchInputRef={{ current: null }} onSearchQueryChange={noop}
        onSearchSubmit={noop} onSelectStatus={noop} onSelectProject={noop} onOpenSourceControl={noop} />
    </>,
  );
  await expectCorners(host, { "button[aria-pressed=true]": EIGHT, ".us-sb-row": EIGHT, ".us-sb-footer-btn": EIGHT, ".pl-sb-row-btn": EIGHT, ".pl-sb-search": EIGHT });
});

it("moves code blocks, quotes, inline code, fields and checkboxes", async () => {
  const host = await mount(
    <V1Boundary>
      <ChatMarkdown text={"Run `pnpm test`.\n\n> A quote.\n\n```ts\nconst corner = 8;\n```"} cwd={undefined} environmentId={GOAT2_ENVIRONMENT_ID} isStreaming={false} />
      <SetupRefusalCard name="setup" command="pnpm install" digest="abc" busy={false} onSkip={noop} onCancel={noop} />
      <Checkbox aria-label="Pick" />
    </V1Boundary>,
  );
  await expectCorners(host, {
    ".chat-markdown-codeblock": CONTROL, ".chat-markdown blockquote": CONTROL, ".chat-markdown :not(pre) > code": MARK,
    "[data-setup-refusal] button": FOUR, "[data-slot=checkbox]": FOUR,
  });
});
