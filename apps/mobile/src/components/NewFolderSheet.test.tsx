import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const navigation = vi.hoisted(() => {
  const listeners = new Map<string, Set<() => void>>();
  return {
    listeners,
    addListener: (event: string, listener: () => void) => {
      const set = listeners.get(event) ?? new Set();
      set.add(listener);
      listeners.set(event, set);
      return () => set.delete(listener);
    },
    emit: (event: string) => {
      for (const listener of [...(listeners.get(event) ?? [])]) listener();
    },
  };
});
vi.mock("@react-navigation/native", () => ({
  useNavigation: () => ({ addListener: navigation.addListener }),
}));
vi.mock("react-native", () => ({
  Platform: { OS: "ios" },
  View: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
  ScrollView: ({ children }: { children?: ReactNode }) => <div>{children}</div>,
}));
vi.mock("./ui/Sheet", () => ({
  Sheet: (props: { title: string; children?: ReactNode; onClose: () => void }) => (
    <section aria-label={props.title}>
      {props.children}
      <button aria-label="Close sheet" onClick={props.onClose} />
    </section>
  ),
}));
vi.mock("./ui/AppText", () => ({
  AppText: (props: { children?: ReactNode; accessibilityRole?: string }) => (
    <span role={props.accessibilityRole}>{props.children}</span>
  ),
  AppTextInput: (props: {
    accessibilityLabel?: string;
    value: string;
    editable?: boolean;
    onChangeText: (value: string) => void;
    onSubmitEditing?: (event: { nativeEvent: { text: string } }) => void;
  }) => (
    <input
      aria-label={props.accessibilityLabel}
      value={props.value}
      readOnly={props.editable === false}
      onChange={(event) => props.onChangeText(event.currentTarget.value)}
      onKeyDown={(event) => {
        if (event.key === "Enter") props.onSubmitEditing?.({ nativeEvent: { text: event.currentTarget.value } });
      }}
    />
  ),
}));
vi.mock("./ui/Button", () => ({
  Button: (props: { label: string; disabled?: boolean; loading?: boolean; onPress: () => void }) => (
    <button disabled={props.disabled || props.loading} aria-busy={props.loading} onClick={props.onPress}>
      {props.label}
    </button>
  ),
}));

import { NewFolderSheet } from "./NewFolderSheet";

const roots: Root[] = [];
afterEach(() => {
  for (const root of roots.splice(0)) act(() => root.unmount());
  document.body.innerHTML = "";
});

function mount(props: Partial<Parameters<typeof NewFolderSheet>[0]> = {}) {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  const onSubmit = vi.fn<(name: string) => Promise<string | null>>(async () => null);
  const onClose = vi.fn();
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  roots.push(root);
  act(() =>
    root.render(
      <NewFolderSheet location="goat2" initialName="" nested onSubmit={onSubmit} onClose={onClose} {...props} />,
    ),
  );
  const input = () => container.querySelector<HTMLInputElement>('input[aria-label="Folder name"]');
  const create = () =>
    [...container.querySelectorAll("button")].find((button) => button.textContent === "Create") ?? null;
  const alert = () => container.querySelector('[role="alert"]')?.textContent ?? null;
  const type = (value: string) =>
    act(() => {
      const field = input();
      if (!field) throw new Error("name field missing");
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(field, value);
      field.dispatchEvent(new Event("input", { bubbles: true }));
    });
  const press = async () => {
    await act(async () => {
      create()?.click();
    });
  };
  return { container, onSubmit, onClose, input, create, alert, type, press };
}

describe("NewFolderSheet", () => {
  it("says where the folder goes and starts with the given name", () => {
    const sheet = mount({ location: "~/Developer/", initialName: "new-app", nested: false });
    expect(sheet.container.textContent).toContain("New folder in ~/Developer/");
    expect(sheet.input()?.value).toBe("new-app");
    expect(sheet.container.querySelector('section[aria-label="New folder"]')).not.toBeNull();
  });

  it("sends the trimmed name and keeps a refusal under the field until the name changes", async () => {
    const sheet = mount();
    sheet.onSubmit.mockResolvedValueOnce("A file or folder with this name already exists.");
    sheet.type("  docs  ");
    await sheet.press();
    expect(sheet.onSubmit).toHaveBeenCalledWith("docs");
    expect(sheet.alert()).toBe("A file or folder with this name already exists.");
    expect(sheet.onClose).not.toHaveBeenCalled();
    sheet.type("docs-2");
    expect(sheet.alert()).toBeNull();
  });

  it("submits from the keyboard and leaves closing to the caller on success", async () => {
    const sheet = mount();
    sheet.type("a/b");
    await act(async () => {
      sheet.input()?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(sheet.onSubmit).toHaveBeenCalledWith("a/b");
    expect(sheet.alert()).toBeNull();
  });

  it("closes on an empty name without asking the host", async () => {
    const sheet = mount();
    sheet.type("   ");
    await act(async () => {
      sheet.input()?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(sheet.onSubmit).not.toHaveBeenCalled();
    expect(sheet.onClose).toHaveBeenCalledTimes(1);
    expect(sheet.create()?.disabled).toBe(true);
  });

  it("sends the text the native field holds when the keyboard submits (IME composition)", async () => {
    const sheet = mount();
    sheet.type("doc");
    const field = sheet.input();
    if (!field) throw new Error("name field missing");
    // Composed text the field shows before onChangeText reported it.
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(field, "docs");
    await act(async () => {
      field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(sheet.onSubmit).toHaveBeenCalledWith("docs");
  });

  it("catches a name the host refuses anyway before sending it", async () => {
    const nested = mount();
    nested.type("a/../b");
    await nested.press();
    expect(nested.onSubmit).not.toHaveBeenCalled();
    expect(nested.alert()).toBe("Use a plain folder name: no “..”, control characters or reserved names.");
    nested.type("/etc/x");
    await nested.press();
    expect(nested.alert()).toBe("The folder has to stay inside this workspace.");

    const single = mount({ nested: false });
    single.type("a/b");
    await single.press();
    expect(single.onSubmit).not.toHaveBeenCalled();
    expect(single.alert()).toBe("Use a plain folder name: no “..”, control characters or reserved names.");
  });

  it("holds Create while the host answers", async () => {
    const sheet = mount();
    const answer = Promise.withResolvers<string | null>();
    sheet.onSubmit.mockReturnValueOnce(answer.promise);
    sheet.type("docs");
    await sheet.press();
    expect(sheet.create()?.disabled).toBe(true);
    await sheet.press();
    expect(sheet.onSubmit).toHaveBeenCalledTimes(1);
    await act(async () => {
      answer.resolve("The folder could not be created.");
      await answer.promise;
    });
    expect(sheet.create()?.disabled).toBe(false);
    expect(sheet.alert()).toBe("The folder could not be created.");
  });

  // #5648: Files starts the field at the selected folder; that folder exists, so Create waits for a name after it.
  it("keeps Create off until a folder name follows the folder the field started in", async () => {
    const sheet = mount({ initialName: "src/" });
    expect(sheet.input()?.value).toBe("src/");
    expect(sheet.create()?.disabled).toBe(true);
    await act(async () => {
      sheet.input()?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(sheet.onSubmit).not.toHaveBeenCalled();
    expect(sheet.onClose).not.toHaveBeenCalled();
    expect(sheet.alert()).toBe("Type the new folder's name after src/.");
    sheet.type("src/new");
    expect(sheet.alert()).toBeNull();
    expect(sheet.create()?.disabled).toBe(false);
    await sheet.press();
    expect(sheet.onSubmit).toHaveBeenCalledWith("src/new");
  });

  // #5648: a deep link that leaves the screen used to leave the sheet over the next screen.
  it("closes when its screen loses focus, and only then", () => {
    const sheet = mount({ initialName: "src/" });
    expect(sheet.onClose).not.toHaveBeenCalled();
    act(() => navigation.emit("focus"));
    expect(sheet.onClose).not.toHaveBeenCalled();
    act(() => navigation.emit("blur"));
    expect(sheet.onClose).toHaveBeenCalledTimes(1);
  });
});
