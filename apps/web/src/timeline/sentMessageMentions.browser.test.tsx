// Owner bug 2026-12-04: the phone draws a sent message's installed skill as a chip and its file mentions and URLs as
// links; the desktop bubble showed all three as plain text. The sent bubble now draws them the way GOAT 1's
// SkillInlineText (apps/web/src/components/chat/SkillInlineText.tsx @905c3e48af9) and the composer chips do, for the
// person's own message and for one relayed from another thread; code stays literal and an unknown `$word` stays text.
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import type { LogLine } from "@goat2/contracts-rs";
import { HostProvider } from "../host/HostProvider.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { blankCard, FakeHost, line } from "../host/fakeHost.ts";
import { memoryStorage } from "../host/outbox.ts";
import { ThreadColumn } from "../threads/ThreadMode.tsx";

vi.setConfig({ testTimeout: 90_000, expect: { poll: { timeout: 30_000 } } });

const AT = "2026-12-04T12:00:00.000Z";
const SHOT_PREFIX = "../../.vitest/sent-message-mentions";
const URL = "https://github.com/goat-si/goat";
const MESSAGE = [
  `Run $cxc-loop on @apps/web/src/App.tsx and read ${URL}`,
  "",
  "Keep `$cxc-loop` and $notaskill as typed; @jun is a person. Also [README.md](README.md).",
  "",
  "```",
  "$cxc-loop @apps/web/src/App.tsx",
  "```",
].join("\n");

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
});

function setTheme(theme: "light" | "dark") {
  document.documentElement.classList.toggle("dark", theme === "dark");
  document.documentElement.style.colorScheme = theme;
}

async function mount(theme: "light" | "dark") {
  setTheme(theme);
  const world = demoWorld();
  const threadId = "t-sent-mentions";
  const card = blankCard(threadId, "user", "Sent message mentions", AT, { botId: null, parent: null, model: "gpt-6-astra", cwd: "/demo/repo" });
  const lines: LogLine[] = [
    line(1, AT, { type: "thread.created", kind: card.kind, title: card.title, projectId: null, botId: null, parent: null, engine: card.engine, followUpMode: card.followUpMode }),
    line(2, AT, { type: "input.accepted", inputId: "in-own", from: { kind: "user" }, mode: "followup", text: MESSAGE, clientRequestId: "req-own" } as unknown as Parameters<typeof line>[2]),
    line(3, AT, { type: "run.started", runId: "r1", inputIds: ["in-own"], generation: 1, engineRef: null }),
    line(4, AT, { type: "run.finished", runId: "r1", outcome: "completed" }),
    line(5, AT, { type: "input.accepted", inputId: "in-relayed", from: { kind: "child", threadId: "t-sender" }, mode: "followup", text: MESSAGE } as unknown as Parameters<typeof line>[2]),
    line(6, AT, { type: "run.started", runId: "r2", inputIds: ["in-relayed"], generation: 1, engineRef: null }),
    line(7, AT, { type: "run.finished", runId: "r2", outcome: "completed" }),
  ];
  world.threads[threadId] = { card: { ...card, appliedSeq: lines.length }, lines };
  const fake = new FakeHost(world, { runStepMs: 60_000 });
  fake.setComposerSkills([
    { name: "cxc-loop", description: "Scoped completion loops", source: "codex", path: "/Users/me/.codex/skills/cxc-loop/SKILL.md" },
  ]);
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "sent-message-mentions" });
  await page.viewport(1000, 900);
  const host = document.createElement("div");
  host.style.cssText = `height:860px;width:960px;display:flex;background:${theme === "dark" ? "#181818" : "#FFFFFF"};`;
  document.body.append(host);
  const root = createRoot(host);
  root.render(
    <HostProvider value={{ client, now: () => new Date(AT), desktop: false, build: null }}>
      <ThreadColumn card={world.threads[threadId]!.card} onStarted={() => {}} />
    </HostProvider>,
  );
  cleanup = () => {
    root.unmount();
    client.close();
    host.remove();
    setTheme("light");
  };
  return host;
}

function bodies(host: HTMLElement) {
  return [...host.querySelectorAll<HTMLElement>("[data-user-message-body]")];
}

function expectRichBody(body: HTMLElement) {
  // The installed skill: one chip with the skill's name, none for the code copies or the unknown $word.
  const skillChips = [...body.querySelectorAll<HTMLElement>('[data-context-chip-kind="skill"], [aria-label^="Skill "]')];
  expect(skillChips.map((chip) => chip.getAttribute("aria-label"))).toEqual(["Skill cxc-loop. Show details"]);
  expect(skillChips[0]!.textContent).toContain("cxc-loop");
  // The file mention, and the link the composer sends for a picked file: file chips naming the files that open them.
  const fileLinks = [...body.querySelectorAll<HTMLElement>(".chat-markdown-file-link")];
  expect(fileLinks.map((link) => link.textContent)).toEqual(["App.tsx", "README.md"]);
  expect(fileLinks[0]!.textContent).toContain("App.tsx");
  expect(fileLinks[0]!.getAttribute("title")).toContain("apps/web/src/App.tsx");
  expect(fileLinks.every((link) => link.tagName === "BUTTON")).toBe(true);
  // The URL: an anchor that opens outside the app.
  const anchors = [...body.querySelectorAll<HTMLAnchorElement>(`a[href="${URL}"]`)];
  expect(anchors).toHaveLength(1);
  expect(anchors[0]!.target).toBe("_blank");
  expect(anchors[0]!.rel).toContain("noopener");
  // Code stays literal and the unknown $word stays text.
  const codes = [...body.querySelectorAll("code")].map((code) => code.textContent);
  expect(codes).toContain("$cxc-loop");
  expect(codes.some((code) => code?.includes("$cxc-loop @apps/web/src/App.tsx"))).toBe(true);
  for (const code of body.querySelectorAll("code")) {
    expect(code.querySelector("button, a, [aria-label^='Skill ']")).toBeNull();
  }
  expect(body.textContent).toContain("$notaskill");
  expect(body.textContent).toContain("@jun is a person");
  return { skill: skillChips[0]!, file: fileLinks[0]!, anchor: anchors[0]! };
}

it.each(["light", "dark"] as const)(
  "draws skills, file mentions and links in a sent message and in one relayed from another thread (%s)",
  async (theme) => {
    const host = await mount(theme);
    await expect.poll(() => bodies(host).length).toBe(1);
    const own = bodies(host)[0]!;
    await expect.poll(() => own.querySelectorAll('[aria-label^="Skill "]').length).toBe(1);
    const parts = expectRichBody(own);

    // Keyboard: the skill chip, the file chip and the link are reached in order with Tab, and each shows its focus ring.
    parts.skill.focus();
    expect(document.activeElement).toBe(parts.skill);
    await userEvent.keyboard("{Tab}");
    expect(document.activeElement).toBe(parts.file);
    expect(getComputedStyle(parts.file).outlineStyle).not.toBe("none");
    await userEvent.keyboard("{Tab}");
    expect(document.activeElement).toBe(parts.anchor);
    expect(getComputedStyle(parts.anchor).outlineStyle).not.toBe("none");

    // The message relayed from another thread folds under "Sent by ...": opened, it draws the same way.
    const fold = [...host.querySelectorAll<HTMLButtonElement>("button[aria-expanded]")].find((button) =>
      button.textContent?.includes("Run $cxc-loop") || button.textContent?.includes("Run cxc-loop"),
    );
    expect(fold).toBeDefined();
    fold!.click();
    await expect.poll(() => bodies(host).length).toBe(2);
    expectRichBody(bodies(host)[1]!);

    (document.activeElement as HTMLElement | null)?.blur();
    // Code blocks highlight after their first paint; the picture waits for the highlighter.
    await new Promise((resolve) => setTimeout(resolve, 2_000));
    await page.screenshot({ path: `${SHOT_PREFIX}-${theme}.png` });
  },
);

