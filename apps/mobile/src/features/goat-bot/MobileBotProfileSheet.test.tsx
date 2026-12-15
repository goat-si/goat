import React, { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vite-plus/test";

vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: () => null }));
vi.mock("./GoatBotFace", () => ({
  GoatBotFace: () => <i data-goat-head="" />,
  GoatBotFaceAvatar: ({ emoji, imageUri }: { emoji?: string | null; imageUri?: string | null }) => (
    <span data-avatar-img={imageUri ?? undefined}>{emoji}</span>
  ),
}));
const uuid = vi.hoisted(() => ({ next: 0 }));
vi.mock("../../lib/uuid", () => ({ uuidv4: () => `face-test-${++uuid.next}` }));
vi.mock("./MobileBotFacePreset", async () => {
  const { SHAPES } = await import("@goat2/bot-face/shapes");
  return { MobileBotFacePreset: ({ shape, color }: { shape: string; color?: string }) => <i data-shape={shape} data-color={color} />,
    mobileBotShape: (value: string) => Object.hasOwn(SHAPES, value) ? value : null };
});
vi.mock("react-native", () => ({
  Modal: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ScrollView: ({ children }: { children?: ReactNode }) => <div data-scroll>{children}</div>,
  Text: ({ children, accessibilityRole }: { children?: ReactNode; accessibilityRole?: string }) => (
    <span role={accessibilityRole}>{children}</span>
  ),
  TextInput: ({
    accessibilityLabel,
    value,
    onChangeText,
    onBlur,
  }: {
    accessibilityLabel: string;
    value: string;
    onChangeText: (text: string) => void;
    onBlur?: () => void;
  }) => (
    <input
      aria-label={accessibilityLabel}
      value={value}
      onChange={(event) => onChangeText(event.target.value)}
      onBlur={onBlur}
    />
  ),
  Pressable: ({
    children,
    onPress,
    disabled,
    accessibilityLabel,
    accessibilityState,
    accessibilityRole,
  }: {
    children?: ReactNode;
    onPress?: () => void;
    disabled?: boolean;
    accessibilityLabel?: string;
    accessibilityState?: { expanded?: boolean; checked?: boolean; selected?: boolean };
    accessibilityRole?: string;
  }) => (
    <button
      onClick={onPress}
      disabled={disabled}
      aria-label={accessibilityLabel}
      aria-expanded={accessibilityState?.expanded}
      aria-checked={accessibilityState?.checked}
      aria-selected={accessibilityState?.selected}
      role={accessibilityRole}
    >
      {children}
    </button>
  ),
  Switch: ({
    accessibilityLabel,
    value,
    disabled,
    onValueChange,
  }: {
    accessibilityLabel?: string;
    value?: boolean;
    disabled?: boolean;
    onValueChange?: (next: boolean) => void;
  }) => (
    <input
      type="checkbox"
      role="switch"
      aria-label={accessibilityLabel}
      checked={Boolean(value)}
      disabled={disabled}
      onChange={(event) => onValueChange?.(event.target.checked)}
    />
  ),
}));

import { MobileBotProfileSheet } from "./MobileBotProfileSheet";
import { SafeGTContext } from "../../i18n/safeGT";

it("saves a bot's selected runtime mode", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  await mount(onSubmit);
  expect(container.querySelector('button[aria-label="Full access"]')?.getAttribute("aria-checked")).toBe("true");
  await act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Supervised"]')!.click());
  await act(async () => save().click());
  expect(onSubmit).toHaveBeenCalledExactlyOnceWith({ runtimeMode: "approval-required" });
});

it("defaults final confirmation to off and saves when toggled on", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  await mount(onSubmit);
  const toggle = container.querySelector<HTMLInputElement>('input[role="switch"][aria-label="Final confirmation before external actions"]')!;
  expect(toggle).not.toBeNull();
  expect(toggle.checked).toBe(false);
  await act(async () => toggle.click());
  await act(async () => save().click());
  expect(onSubmit).toHaveBeenCalledExactlyOnceWith({ finalConfirm: true });
});

it("offers the face picker for the main bot without sending an unchanged avatar when renaming", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  await mount(onSubmit, true, "edit", undefined, { isMainBot: true });
  expect(container.querySelector('button[aria-label="Classic GOAT"]')).not.toBeNull();
  expect(container.querySelector('button[aria-label="Cat"]')).not.toBeNull();
  expect(container.querySelector('button[aria-label="Shuffle"]')).not.toBeNull();
  await type("Name", "Coordinator");
  await act(async () => save().click());
  expect(onSubmit).toHaveBeenCalledExactlyOnceWith({ name: "Coordinator" });
});

// Review R2: a member whose old avatar is the literal "goat" is still a member; only the role makes a main bot.
it("keeps the face picker for a member whose avatar is the word goat", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  await mount(onSubmit, true, "edit", undefined, { avatar: "goat" });
  expect(container.querySelector('button[aria-label="Shuffle"]')).not.toBeNull();
  await act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Bean"]')!.click());
  await act(async () => save().click());
  expect(onSubmit).toHaveBeenCalledExactlyOnceWith({ avatar: "bean" });
});

it("shows an existing emoji and keeps it when editing, until a preset is chosen", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  await mount(onSubmit);
  expect(container.textContent).toContain("🐐");
  expect(container.querySelector('button[aria-selected="true"]')).toBeNull();
  await type("Name", "Scout");
  await act(async () => save().click());
  expect(onSubmit).toHaveBeenCalledExactlyOnceWith({ name: "Scout" });
  await act(async () => root?.unmount());
  root = undefined;
  container.remove();
  onSubmit.mockClear();
  await mount(onSubmit);
  await act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Bean"]')!.click());
  await act(async () => save().click());
  expect(onSubmit).toHaveBeenCalledExactlyOnceWith({ avatar: "bean" });
});

it("uses translated labels for every face preset", async () => {
  await mount(async () => null, true, "create", undefined, { translate: (s) => `translated:${s}` });
  expect(container.querySelector('button[aria-label="translated:Squircle"]')).not.toBeNull();
  expect(container.querySelector('button[aria-label="squircle"]')).toBeNull();
});

it("offers face presets and submits a selected shape and colour", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  await mount(onSubmit, true, "create", undefined, { colorEditable: true });
  expect(container.querySelector('input[aria-label="Avatar"]')).toBeNull();
  expect(container.querySelector('button[aria-label="Shuffle"]')).not.toBeNull();
  const bean = container.querySelector<HTMLButtonElement>('button[aria-label="Bean"]');
  expect(bean).not.toBeNull();
  await act(async () => bean!.click());
  expect(bean?.getAttribute("aria-selected")).toBe("true");
  expect(container.querySelector('[data-shape="bean"]')).not.toBeNull();
  await act(async () => swatch("Glacier")!.click());
  expect(container.querySelector('[data-shape="bean"]')?.getAttribute("data-color")).toBe("#3E9DA0");
  await type("Name", "Scout");
  await act(async () => create().click());
  expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({ avatar: "bean", color: "#3E9DA0" }));
});

it("shuffles the preview and submits the shuffled preset", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  await mount(onSubmit, true, "create", undefined, { colorEditable: true });
  await act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Shuffle"]')!.click());
  const selected = container.querySelector<HTMLButtonElement>('button[aria-selected="true"]')!;
  const shape = selected.querySelector('[data-shape]')?.getAttribute("data-shape");
  expect(shape).toBeTruthy();
  await type("Name", "Scout");
  await act(async () => create().click());
  expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({ avatar: shape, color: expect.any(String) }));
});

const initial = { name: "GOAT Bot", avatar: "🐐", purpose: "" };
let root: Root | undefined;
let container: HTMLDivElement;
afterEach(async () => {
  if (root) await act(async () => root?.unmount());
  root = undefined;
  container?.remove();
});

async function mount(
  onSubmit: (changes: object) => Promise<string | null>,
  canSubmit = true,
  mode: "edit" | "create" = "edit",
  children?: ReactNode,
  more: {
    readonly colorEditable?: boolean;
    readonly color?: string | null;
    readonly draftName?: string;
    readonly isMainBot?: boolean;
    readonly avatar?: string;
    readonly translate?: (s: string) => string;
  } = {},
) {
  const onClose = vi.fn();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () =>
    root?.render(
      <SafeGTContext.Provider value={more.translate ?? ((s) => s)}><MobileBotProfileSheet
        mode={mode}
        initial={
          mode === "create"
            ? { name: "", avatar: null, purpose: "" }
            : { ...initial, ...(more.isMainBot ? { avatar: null } : {}), ...(more.avatar === undefined ? {} : { avatar: more.avatar }), ...(more.color === undefined ? {} : { color: more.color }) }
        }
        canSubmit={canSubmit}
        colorEditable={more.colorEditable}
        draftName={more.draftName}
        isMainBot={more.isMainBot}
        onSubmit={onSubmit}
        onClose={onClose}
      >
        {children}
      </MobileBotProfileSheet></SafeGTContext.Provider>,
    ),
  );
  return { onClose };
}
const field = (label: string) =>
  container.querySelector<HTMLInputElement>(`[aria-label="${label}"]`)!;
const save = () => container.querySelector<HTMLButtonElement>('button[aria-label="Save"]')!;
const create = () => container.querySelector<HTMLButtonElement>('button[aria-label="Create"]')!;
async function type(label: string, value: string) {
  await act(async () => {
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
    setter.call(field(label), value);
    field(label).dispatchEvent(new Event("input", { bubbles: true }));
  });
}

it("saves only the changed fields and closes, and a blank name is pointed out on blur", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  const { onClose } = await mount(onSubmit);
  await type("Name", "  ");
  expect(container.textContent).not.toContain("The bot needs a name.");
  await act(async () => field("Name").dispatchEvent(new FocusEvent("focusout", { bubbles: true })));
  expect(container.textContent).toContain("The bot needs a name.");
  await type("Name", "Jarvis ");
  await act(async () => container.querySelector<HTMLButtonElement>('button[aria-label="Bean"]')!.click());
  await type("Purpose", "Watch the deploys.");
  await act(async () => save().click());
  expect(onSubmit).toHaveBeenCalledExactlyOnceWith({
    name: "Jarvis",
    avatar: "bean",
    purpose: "Watch the deploys.",
  });
  expect(onClose).toHaveBeenCalled();
});

it("opens a new bot without an error and points out the missing name only when Create is pressed", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  const { onClose } = await mount(onSubmit, true, "create");
  expect(container.textContent).not.toContain("The bot needs a name.");
  // Leaving the untouched name, say to open More, is not a mistake yet.
  await act(async () => field("Name").dispatchEvent(new FocusEvent("focusout", { bubbles: true })));
  expect(container.textContent).not.toContain("The bot needs a name.");
  await act(async () => create().click());
  expect(container.textContent).toContain("The bot needs a name.");
  expect(onSubmit).not.toHaveBeenCalled();
  expect(onClose).not.toHaveBeenCalled();
  await type("Name", "Scout");
  expect(container.textContent).not.toContain("The bot needs a name.");
  await act(async () => create().click());
  expect(onSubmit).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ name: "Scout", avatar: expect.any(String), purpose: "" }));
});

it("points out a new bot's name the person typed and then cleared, once they leave the field", async () => {
  await mount(
    vi.fn(async (_changes: object) => null),
    true,
    "create",
  );
  await type("Name", "Sc");
  await type("Name", "");
  expect(container.textContent).not.toContain("The bot needs a name.");
  await act(async () => field("Name").dispatchEvent(new FocusEvent("focusout", { bubbles: true })));
  expect(container.textContent).toContain("The bot needs a name.");
});

it("asks a new bot only for a name and a look; its purpose and model wait under More", async () => {
  await mount(async () => null, true, "create", <p>model picker</p>);
  expect(field("Name")).not.toBeNull();
  expect(container.querySelector('button[aria-label="Shuffle"]')).not.toBeNull();
  expect(field("Purpose")).toBeNull();
  expect(container.textContent).not.toContain("model picker");
  const more = container.querySelector<HTMLButtonElement>('button[aria-label="More"]')!;
  expect(more.getAttribute("aria-expanded")).toBe("false");
  await act(async () => more.click());
  expect(more.getAttribute("aria-expanded")).toBe("true");
  expect(field("Purpose")).not.toBeNull();
  expect(container.textContent).toContain("model picker");
});

it("keeps the sheet open with the reason when the save is refused", async () => {
  const { onClose } = await mount(async () => "This request is not allowed.");
  await type("Name", "Jarvis");
  await act(async () => save().click());
  expect(container.querySelector('[role="alert"]')?.textContent).toBe(
    "This request is not allowed.",
  );
  expect(container.querySelector('[role="alert"]')?.closest('[data-scroll]')).toBeNull();
  expect(field("Name").value).toBe("Jarvis");
  expect(onClose).not.toHaveBeenCalled();
});

it("cannot save without permission to edit the bot", async () => {
  await mount(async () => null, false);
  expect(save().disabled).toBe(true);
});
it("opens Edit with the bot's stored purpose and sends nothing when it is unchanged", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  const onClose = vi.fn();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () =>
    root?.render(
      <MobileBotProfileSheet
        mode="edit"
        initial={{ name: "Scout", avatar: null, purpose: "Find sources and summarize them." }}
        canSubmit
        onSubmit={onSubmit}
        onClose={onClose}
      />,
    ),
  );
  expect(field("Purpose").value).toBe("Find sources and summarize them.");
  await act(async () => save().click());
  expect(onSubmit).not.toHaveBeenCalled();
  expect(onClose).toHaveBeenCalled();
});

it("says Creating… to a screen reader while a new bot is being created", async () => {
  const pending = Promise.withResolvers<string | null>();
  await mount(() => pending.promise, true, "create");
  await type("Name", "Scout");
  await act(async () => create().click());
  expect(container.querySelector('button[aria-label="Creating…"]')).not.toBeNull();
  await act(async () => pending.resolve(null));
});

const swatch = (name: string) =>
  container.querySelector<HTMLButtonElement>(`button[role="radio"][aria-label="${name}"]`);

it("offers a new bot's colour where the server stores one, and sends the chosen one", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  await mount(onSubmit, true, "create", undefined, { colorEditable: true });
  await act(async () => swatch("Glacier")?.click());
  expect(swatch("Glacier")?.getAttribute("aria-checked")).toBe("true");
  expect(swatch("Neutral")?.getAttribute("aria-checked")).toBe("false");
  await type("Name", "Scout");
  await act(async () => create().click());
  expect(onSubmit).toHaveBeenCalledExactlyOnceWith({
    name: "Scout",
    avatar: expect.any(String),
    purpose: "",
    color: "#3E9DA0",
  });
});

it("changes or clears an existing bot's colour on Edit, and offers none to an older server", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  await mount(onSubmit, true, "edit", undefined, { colorEditable: true, color: "#1b4ed8" });
  expect(swatch("Goat")?.getAttribute("aria-checked")).toBe("true");
  await act(async () => swatch("Neutral")?.click());
  await act(async () => save().click());
  expect(onSubmit).toHaveBeenCalledExactlyOnceWith({ color: null });
  await act(async () => root?.unmount());
  root = undefined;
  container.remove();

  onSubmit.mockClear();
  await mount(onSubmit, true, "create");
  expect(swatch("Neutral")).toBeNull();
  await type("Name", "Scout");
  await act(async () => create().click());
  expect(onSubmit).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ name: "Scout", avatar: expect.any(String), purpose: "" }));
});

it("starts Edit from a name typed elsewhere and saves it, alone or with other changes", async () => {
  const onSubmit = vi.fn(async (_changes: object) => null);
  await mount(onSubmit, true, "edit", undefined, { draftName: "Ada" });
  expect(field("Name").value).toBe("Ada");
  // Nothing else changed: the typed name alone is the change.
  await act(async () => save().click());
  expect(onSubmit).toHaveBeenLastCalledWith({ name: "Ada" });
  await act(async () => root?.unmount());
  root = undefined;
  await mount(onSubmit, true, "edit", undefined, { draftName: "Ada" });
  await type("Purpose", "Watch the deploys.");
  await act(async () => save().click());
  expect(onSubmit).toHaveBeenLastCalledWith({ name: "Ada", purpose: "Watch the deploys." });
});

it("saves only the edited purpose when another client replaces the name and photo mid-edit", async () => {
  const submit = vi.fn(async (_changes: object) => null);
  await mount(submit);
  await type("Purpose", "Check builds");
  await act(async () => root?.render(
    <SafeGTContext.Provider value={(s) => s}>
      <MobileBotProfileSheet mode="edit" canSubmit onClose={vi.fn()} onSubmit={submit}
        initial={{ ...initial, name: "Changed", avatarImageUrl: "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png" }}
      />
    </SafeGTContext.Provider>,
  ));
  await act(async () => save().click());
  expect(submit).toHaveBeenCalledExactlyOnceWith({ purpose: "Check builds" });
});
