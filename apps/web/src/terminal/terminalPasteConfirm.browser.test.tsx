// The question before a hazardous terminal paste, in Chromium with the real drawer, Ghostty surface and demo host:
// Cancel has the focus, nothing is sent before an answer, and the terminal has the focus again afterwards.
import { ThreadId } from "@goat2/contracts";
import { DEFAULT_RESOLVED_KEYBINDINGS } from "@goat2/client/runtime/shared/keybindings";
import { createRoot } from "react-dom/client";
import { afterAll, beforeAll, expect, it, vi } from "vitest";
import { userEvent } from "vitest/browser";
import { PersistentThreadTerminalDrawer } from "../components/PersistentThreadTerminals.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { installTerminalHost } from "../state/terminal";
import { useTerminalUiStateStore } from "../terminalUiStateStore";
import { GhosttyTerminalSurface } from "./ghostty/surface";
import { threadRefOf } from "./projectScriptRun";

vi.setConfig({ testTimeout: 60_000, expect: { poll: { timeout: 15_000 } } });

const THREAD = "t-copy";
const fake = new FakeHost(demoWorld(), { connect: "open" });
const client = new HostClient(fake, { outbox: memoryStorage(), cache: null } as unknown as ConstructorParameters<typeof HostClient>[1]);
const uninstall = installTerminalHost(client);
const box = document.createElement("div");
box.style.cssText = "width:1000px;height:640px;display:flex;flex-direction:column";
document.body.append(box);
const root = createRoot(box);
const sent: string[] = [];
let surface: GhosttyTerminalSurface | undefined;
const create = GhosttyTerminalSurface.create.bind(GhosttyTerminalSurface);
vi.spyOn(GhosttyTerminalSurface, "create").mockImplementation(async (mount, options) => {
  // Getters stay live; only what the terminal sends is recorded.
  const recorded = Object.defineProperties({}, {
    ...Object.getOwnPropertyDescriptors(options),
    onData: { value: (data: string) => void sent.push(data) },
  }) as typeof options;
  surface = await create(mount, recorded);
  return surface;
});

beforeAll(async () => {
  useTerminalUiStateStore.getState().setTerminalOpen(threadRefOf(THREAD), true);
  root.render(
    <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
      <PersistentThreadTerminalDrawer threadRef={threadRefOf(THREAD)} threadId={ThreadId.make(THREAD)} active
        composerHeight={0} launchContext={null} keybindings={DEFAULT_RESOLVED_KEYBINDINGS}
        splitShortcutLabel={undefined} splitVerticalShortcutLabel={undefined} newShortcutLabel={undefined}
        closeShortcutLabel={undefined} onAddTerminalContext={() => {}} />
    </HostProvider>,
  );
  await vi.waitFor(() => expect(surface?.input.readOnly).toBe(false), { timeout: 15_000 });
  surface!.write("\x1b[?2004h");
  await vi.waitFor(() => expect(surface!.isBracketedPaste()).toBe(true), { timeout: 15_000 });
}, 60_000);

afterAll(() => {
  root.unmount();
  uninstall();
  client.close();
  box.remove();
});

const typed = () => sent.join("");
const dialog = () => document.querySelector<HTMLElement>("[data-terminal-paste-confirm]");
const button = (name: string) =>
  [...(dialog()?.querySelectorAll("button") ?? [])].find((element) => element.textContent === name);

function paste(text: string) {
  surface!.focus();
  const data = new DataTransfer();
  data.setData("text/plain", text);
  surface!.input.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data, cancelable: true, bubbles: true }));
}

it("loads the terminal's symbol font and draws on a sized canvas", async () => {
  expect(box.querySelector("canvas")?.width).toBeGreaterThan(1);
  await vi.waitFor(() => {
    const fonts = Array.from(document.fonts, (face) => ({ family: face.family, status: face.status }));
    expect(fonts).toContainEqual({ family: '"Symbols Nerd Font Mono"', status: "loaded" });
  }, { timeout: 15_000 });
});

it("focuses Cancel, so Enter right after the paste sends nothing", async () => {
  paste("echo safe\x1b[201~\rrm -rf ~");
  await expect.poll(() => document.activeElement?.textContent).toBe("Cancel");
  expect(dialog()?.textContent).toContain("<ESC[201~>");
  expect(typed()).toBe("");
  await userEvent.keyboard("{Enter}");
  await expect.poll(dialog).toBeNull();
  expect(typed()).toBe("");
  await expect.poll(() => document.activeElement === surface!.input).toBe(true);
});

it("cancels with Escape", async () => {
  paste("a\0b");
  await expect.poll(() => document.activeElement?.textContent).toBe("Cancel");
  await userEvent.keyboard("{Escape}");
  await expect.poll(dialog).toBeNull();
  expect(typed()).toBe("");
});

it("sends the paste without its control characters", async () => {
  paste("echo one\x1b[201~\x03 two");
  await expect.poll(() => button("Paste without control characters")).toBeTruthy();
  button("Paste without control characters")!.click();
  await expect.poll(typed).toContain("echo one two");
  expect(typed()).not.toContain("\x03");
  await expect.poll(dialog).toBeNull();
});

it("offers no cleaning for a paste that is only large", async () => {
  paste("x".repeat(20_000));
  await expect.poll(() => button("Paste anyway")).toBeTruthy();
  expect(button("Paste without control characters")).toBeUndefined();
  expect(dialog()?.textContent).toContain("Only the beginning is shown.");
  button("Cancel")!.click();
  await expect.poll(dialog).toBeNull();
});

it("closes the question with its terminal and sends nothing", async () => {
  sent.length = 0;
  paste("a\0b");
  await expect.poll(dialog).not.toBeNull();
  root.render(null);
  await expect.poll(dialog).toBeNull();
  expect(typed()).toBe("");
});
