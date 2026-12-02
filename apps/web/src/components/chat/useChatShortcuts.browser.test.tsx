import type { KeybindingCommand, ResolvedKeybindingsConfig } from "@goat/contracts";
import { useEffect } from "react";
import { expect, it } from "vite-plus/test";
import { userEvent } from "vite-plus/test/browser";

import { surfaceShortcutKey } from "~/lib/surfaceShortcutKey";
import { render } from "../../../test/render";
import type { ChatComposerHandle } from "./ChatComposer";
import { useChatShortcuts } from "./useChatShortcuts";

const shortcutContext = {
  terminalFocus: false,
  terminalOpen: false,
  previewFocus: false,
  previewOpen: false,
  isWeb: true,
  isDesktop: false,
  modelPickerOpen: false,
};

const focusOnMount = (element: HTMLElement | null) => element?.focus();

const ctrl = (key: string, command: KeybindingCommand, shiftKey = false) => ({
  command,
  shortcut: { key, metaKey: false, ctrlKey: true, shiftKey, altKey: false, modKey: false },
});

// Stands in for the right panel's launcher, which needs the whole app around it. Like the
// real one it takes focus, advertises its letters in `data-surface-launcher-keys`, and
// claims one from its own window capture listener unless the key was already handled.
function Launcher(props: { keys: string; received: string[] }) {
  useEffect(() => {
    const claim = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      const key = surfaceShortcutKey(event);
      if (key === null || !props.keys.toLowerCase().includes(key)) return;
      event.preventDefault();
      props.received.push(event.key);
    };
    window.addEventListener("keydown", claim, true);
    return () => window.removeEventListener("keydown", claim, true);
  }, [props.keys, props.received]);
  return (
    <div
      ref={focusOnMount}
      tabIndex={0}
      aria-label="Open a surface"
      data-surface-launcher-keys={props.keys}
    />
  );
}

// The chat's shortcut listener registers when the chat mounts, so a launcher that opens
// later registers after it. Tests mount the chat first and add the launcher by rerendering.
function Chat(props: {
  composerKeys: string[];
  launcher?: { keys: string; received: string[] };
  scriptKeybindings?: ResolvedKeybindingsConfig;
  scriptsRan?: string[];
}) {
  useChatShortcuts({
    enabled: true,
    keybindings: [],
    scriptKeybindings: props.scriptKeybindings ?? [],
    getShortcutContext: () => shortcutContext,
    threadFindActive: false,
    // Type-to-focus only calls insertTextAtEnd, so the stand-in composer implements just that.
    composerRef: {
      current: {
        insertTextAtEnd: (key: string) => {
          props.composerKeys.push(key);
          return true;
        },
      } as Partial<ChatComposerHandle> as ChatComposerHandle,
    },
    branchToolbarRef: { current: null },
    closeThreadFind: () => {},
    commands: {},
    fallback: (command) =>
      props.scriptsRan ? () => void props.scriptsRan?.push(command) : undefined,
  });
  return props.launcher ? <Launcher {...props.launcher} /> : null;
}

// router: false because the chat shortcuts and the launcher stand-in never navigate.
const options = { router: false } as const;

it("leaves the launcher's letters to the launcher, in either case", async () => {
  const composerKeys: string[] = [];
  const received: string[] = [];
  await using screen = await render(<Chat composerKeys={composerKeys} />, options);
  await screen.rerender(<Chat composerKeys={composerKeys} launcher={{ keys: "BT", received }} />);

  await userEvent.keyboard("tT");

  expect(received).toEqual(["t", "T"]);
  expect(composerKeys).toEqual([]);
});

it("still types other letters into the composer while the launcher is open", async () => {
  const composerKeys: string[] = [];
  const received: string[] = [];
  await using screen = await render(<Chat composerKeys={composerKeys} />, options);
  await screen.rerender(<Chat composerKeys={composerKeys} launcher={{ keys: "BT", received }} />);

  await userEvent.keyboard("a");

  expect(composerKeys).toEqual(["a"]);
  expect(received).toEqual([]);
});

it("leaves a non-Latin launcher letter to the launcher by its physical key", async () => {
  const composerKeys: string[] = [];
  const received: string[] = [];
  await using screen = await render(<Chat composerKeys={composerKeys} />, options);
  await screen.rerender(<Chat composerKeys={composerKeys} launcher={{ keys: "BT", received }} />);

  // Playwright cannot press a key its US layout lacks, so send what a Ukrainian T key sends.
  const event = new KeyboardEvent("keydown", {
    key: "\u0435",
    code: "KeyT",
    bubbles: true,
    cancelable: true,
  });
  (document.activeElement ?? document.body).dispatchEvent(event);

  expect(composerKeys).toEqual([]);
  expect(received).toEqual(["\u0435"]);
});

it.each([
  { key: "b", code: "KeyN", composer: [], launcher: ["b"] },
  { key: "x", code: "KeyB", composer: ["x"], launcher: [] },
  { key: "è", code: "KeyT", composer: ["è"], launcher: [] },
])("routes $key on $code by the typed letter", async ({ key, code, composer, launcher }) => {
  const composerKeys: string[] = [];
  const received: string[] = [];
  await using screen = await render(<Chat composerKeys={composerKeys} />, options);
  await screen.rerender(<Chat composerKeys={composerKeys} launcher={{ keys: "BT", received }} />);

  const event = new KeyboardEvent("keydown", { key, code, bubbles: true, cancelable: true });
  (document.activeElement ?? document.body).dispatchEvent(event);

  expect(composerKeys).toEqual(composer);
  expect(received).toEqual(launcher);
});

function MainAndSideShortcuts(props: { events: string[] }) {
  const rules = [
    {
      command: "rightPanel.toggle" as const,
      shortcut: {
        key: "b",
        metaKey: false,
        ctrlKey: true,
        shiftKey: false,
        altKey: true,
        modKey: false,
      },
    },
    {
      command: "thread.stop" as const,
      shortcut: {
        key: "x",
        metaKey: false,
        ctrlKey: true,
        shiftKey: true,
        altKey: false,
        modKey: false,
      },
    },
    {
      command: "modelPicker.toggle" as const,
      shortcut: {
        key: "m",
        metaKey: false,
        ctrlKey: true,
        shiftKey: false,
        altKey: true,
        modKey: false,
      },
    },
  ];
  const input = (embedded: boolean) => ({
    embedded,
    enabled: true,
    keybindings: rules,
    scriptKeybindings: [],
    getShortcutContext: () => shortcutContext,
    threadFindActive: false,
    composerRef: {
      current: {
        insertTextAtEnd: (key: string) => {
          props.events.push(`${embedded ? "side" : "main"}:${key}`);
          return true;
        },
        toggleModelPicker: () => props.events.push(embedded ? "side-model" : "main-model"),
      } as Partial<ChatComposerHandle> as ChatComposerHandle,
    },
    branchToolbarRef: { current: null },
    closeThreadFind: () => {},
    commands: {
      "rightPanel.toggle": () => void props.events.push(embedded ? "side-panel" : "main-panel"),
      "thread.stop": () => void props.events.push(embedded ? "side-stop" : "main-stop"),
    },
    fallback: () => undefined,
  });
  useChatShortcuts(input(false));
  useChatShortcuts(input(true));
  return (
    <>
      <textarea aria-label="Main composer" />
      <div data-side-chat-surface>
        <textarea aria-label="Side composer" />
        <div role="region" aria-label="Side conversation" tabIndex={0} />
      </div>
    </>
  );
}

it("keeps side chat shortcuts scoped while panel shortcuts reach the main view", async () => {
  const events: string[] = [];
  await using screen = await render(<MainAndSideShortcuts events={events} />, options);
  await userEvent.click(screen.getByRole("textbox", { name: "Side composer" }));
  await userEvent.keyboard("{Control>}{Alt>}b{/Alt}{/Control}");
  await userEvent.keyboard("{Control>}{Shift>}x{/Shift}{/Control}");
  await userEvent.keyboard("{Control>}{Alt>}m{/Alt}{/Control}");
  expect(events).toEqual(["main-panel", "side-model"]);
  await userEvent.click(screen.getByRole("textbox", { name: "Main composer" }));
  await userEvent.keyboard("{Control>}{Shift>}x{/Shift}{/Control}");
  expect(events).toEqual(["main-panel", "side-model", "main-stop"]);
});

it.each(["video", "audio"] as const)(
  "leaves keys to a focused %s player with controls",
  async (media) => {
    const composerKeys: string[] = [];
    await using _screen = await render(
      <>
        <Chat composerKeys={composerKeys} />
        {media === "video" ? (
          <video ref={focusOnMount} controls />
        ) : (
          <audio ref={focusOnMount} controls />
        )}
      </>,
      options,
    );

    await userEvent.keyboard(" m");
    expect(composerKeys).toEqual([]);

    (document.activeElement as HTMLElement).blur();
    await userEvent.keyboard("a");
    expect(composerKeys).toEqual(["a"]);
  },
);

it("leaves keys alone while a fallback context menu is open", async () => {
  const composerKeys: string[] = [];
  await using screen = await render(
    <>
      <Chat composerKeys={composerKeys} />
      <div ref={focusOnMount} role="menu" data-context-menu="true" tabIndex={-1} />
    </>,
    options,
  );

  await userEvent.keyboard("a");
  expect(composerKeys).toEqual([]);

  await screen.rerender(<Chat composerKeys={composerKeys} />);
  await userEvent.keyboard("a");
  expect(composerKeys).toEqual(["a"]);
});

it("leaves project-script shortcuts alone inside a keybinding capture field", async () => {
  const scriptsRan: string[] = [];
  const prevented: boolean[] = [];
  await using screen = await render(
    <>
      <Chat
        composerKeys={[]}
        scriptKeybindings={[ctrl("y", "script.build.run", true)]}
        scriptsRan={scriptsRan}
      />
      <input
        ref={focusOnMount}
        aria-label="Keybinding"
        data-keybinding-capture=""
        readOnly
        onKeyDown={(event) => {
          if (event.key.toLowerCase() === "y") prevented.push(event.defaultPrevented);
        }}
      />
      <button type="button">Outside</button>
    </>,
    options,
  );

  await userEvent.keyboard("{Control>}{Shift>}Y{/Shift}{/Control}");
  expect(scriptsRan).toEqual([]);
  expect(prevented).toEqual([false]);

  await userEvent.click(screen.getByRole("button", { name: "Outside" }));
  await userEvent.keyboard("{Control>}{Shift>}Y{/Shift}{/Control}");
  expect(scriptsRan).toEqual(["script.build.run"]);
});
