// @vitest-environment jsdom
import type { ReactNode } from "react";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vite-plus/test";

const { Children } = vi.hoisted(() => ({
  Children: ({ children }: { children?: ReactNode }) => <>{children}</>,
}));

vi.mock("react-native", () => ({
  View: ({ children, accessibilityRole, accessibilityState }: { children?: ReactNode; accessibilityRole?: string; accessibilityState?: { checked?: boolean; disabled?: boolean } }) => (
    <div role={accessibilityRole} aria-checked={accessibilityState?.checked} aria-disabled={accessibilityState?.disabled}>
      {children}
    </div>
  ),
  Pressable: ({ children, onPress, disabled, accessibilityLabel }: { children?: ReactNode; onPress?: () => void; disabled?: boolean; accessibilityLabel?: string }) => (
    <button aria-label={accessibilityLabel} disabled={disabled} onClick={onPress}>
      {children}
    </button>
  ),
}));
vi.mock("../../components/ui/AppActivityIndicator", () => ({ AppActivityIndicator: () => <span>Loading</span> }));
vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children, accessibilityRole }: { children?: ReactNode; accessibilityRole?: string }) => <span role={accessibilityRole}>{children}</span>,
  AppTextInput: (props: { accessibilityLabel?: string; value?: string; onChangeText?: (value: string) => void; onSubmitEditing?: () => void }) => (
    <input aria-label={props.accessibilityLabel} value={props.value ?? ""} onInput={(event) => props.onChangeText?.(event.currentTarget.value)} />
  ),
}));
vi.mock("../../components/ui/AppSymbol", () => ({ SymbolView: ({ name }: { name: string }) => <span data-symbol={name} /> }));
vi.mock("./components/SettingsSection", () => ({
  SettingsSection: ({ title, children }: { title?: string; children?: ReactNode }) => (
    <section aria-label={title}>
      <h2>{title}</h2>
      {children}
    </section>
  ),
}));
void Children;

import { DirectConnectionView, type DirectConnectionViewProps } from "./DirectConnectionView";

const gt = (source: string, options?: Readonly<Record<string, unknown>>) =>
  source.replace(/\{(\w+)\}/g, (_, key: string) => String(options?.[key] ?? ""));

function render(props: Partial<DirectConnectionViewProps>) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  const all: DirectConnectionViewProps = {
    gt,
    machine: "Studio",
    diagnosis: { kind: "direct", reason: "direct" },
    hostLan: undefined,
    routes: [],
    canTryDirect: false,
    tryingDirect: false,
    onTryDirect: vi.fn(),
    onAddRoute: vi.fn(async () => null),
    onRemoveRoute: vi.fn(),
    ...props,
  };
  act(() => root.render(<DirectConnectionView {...all} />));
  return {
    container,
    props: all,
    button: (label: string) => Array.from(container.querySelectorAll("button")).find((el) => (el.getAttribute("aria-label") ?? el.textContent) === label),
    [Symbol.dispose]() {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    },
  };
}

function type(input: HTMLInputElement, value: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

describe("DirectConnectionView (Part 8 TS-4)", () => {
  it("names why no direct path was found, with its cause code", () => {
    const cases = [
      ["lan_mode_off", "Studio has LAN connections off"],
      ["permission_denied", "Local Network access is off"],
      ["mdns_not_found", "This phone did not find Studio on this network."],
      ["timeout", "but it did not answer in time"],
    ] as const;
    for (const [code, text] of cases) {
      using view = render({ diagnosis: { kind: "relay-only", reason: "relay-first" }, zeroDirect: code });
      expect(view.container.textContent).toContain(text);
      expect(view.container.textContent).toContain(`Cause: ${code}`);
    }
    using none = render({ zeroDirect: null });
    expect(none.container.textContent).not.toContain("Cause:");
  });

  it("shows the active path and the relays this phone dials", () => {
    using relay = render({ diagnosis: { kind: "relay-only", reason: "relay-first" }, activePath: "relay", relays: ["relay.example", "fallback.example"] });
    expect(relay.container.textContent).toContain("Active path: Relay");
    expect(relay.container.textContent).toContain("Relays this phone dials: relay.example, fallback.example");
    using direct = render({ activePath: "direct", relays: ["relay.example"] });
    expect(direct.container.textContent).toContain("Active path: Direct");
    using unknown = render({ activePath: null, relays: [] });
    expect(unknown.container.textContent).not.toContain("Active path");
    expect(unknown.container.textContent).not.toContain("Relays this phone dials");
  });

  it("names a relay session and offers the person a direct try only then", () => {
    using relay = render({ diagnosis: { kind: "relay-only", reason: "relay-first" }, canTryDirect: true });
    expect(relay.container.textContent).toContain("Through a relay");
    expect(relay.container.textContent).toContain("The relay answered first.");
    act(() => relay.button("Try direct connection")?.click());
    expect(relay.props.onTryDirect).toHaveBeenCalledOnce();
    using direct = render({});
    expect(direct.container.textContent).toContain("Connected directly");
    expect(direct.button("Try direct connection")).toBeUndefined();
  });

  it("explains each class it can tell, and says it is checking otherwise", () => {
    using refused = render({ diagnosis: { kind: "auth-mismatch", reason: "not-listed" } });
    expect(refused.container.textContent).toContain("Studio no longer lists this phone.");
    using tailnet = render({ diagnosis: { kind: "tailnet-unreachable", reason: "phone-tailnet-off" } });
    expect(tailnet.container.textContent).toContain("Tailnet not reachable");
    expect(tailnet.container.textContent).toContain("This phone shows no Tailscale address.");
    using unknown = render({ diagnosis: null });
    expect(unknown.container.textContent).toContain("Checking the connection…");
  });

  it("shows the computer's mode read-only with TS-2's notes, and says when it cannot", () => {
    using tailnet = render({ hostLan: { enabled: true, mode: "tailnet", reason: "relayless", direct: "100.64.0.1:47021" } });
    const radios = Array.from(tailnet.container.querySelectorAll('[role="radio"]'));
    expect(radios.map((el) => [el.textContent, el.getAttribute("aria-checked"), el.getAttribute("aria-disabled")])).toEqual([
      ["Off (relay only)", "false", "true"],
      ["Tailnet direct", "true", "true"],
      ["LAN + Tailnet", "false", "true"],
    ]);
    expect(tailnet.container.textContent).toContain("No relay can reach this computer");
    expect(tailnet.container.textContent).toContain("Listening on 100.64.0.1:47021");
    expect(tailnet.container.textContent).toContain("Change this on Studio: Settings › Machines › Direct connections.");
    using windows = render({ hostLan: { enabled: false, mode: "lan", relayOnly: true } });
    expect(windows.container.querySelector('[aria-checked="true"]')?.textContent).toBe("Off (relay only)");
    expect(windows.container.textContent).toContain("Windows is relay only.");
    using unknown = render({ hostLan: undefined });
    expect(unknown.container.textContent).toContain("Connect to Studio to see its direct mode.");
    expect(unknown.container.querySelector('[role="radio"]')).toBeNull();
    using older = render({ hostLan: null });
    expect(older.container.textContent).toContain("Studio does not report its direct mode.");
  });

  it("lists the routes with their network and origin, removes only the ones added here", () => {
    using view = render({
      routes: [
        { route: "studio.tail1234.ts.net:47021", added: true },
        { route: "100.101.1.2:47021", added: false },
        { route: "192.168.1.5:47021", added: false },
      ],
    });
    expect(view.container.textContent).toContain("MagicDNS · Added on this phone");
    expect(view.container.textContent).toContain("Tailnet · From pairing");
    expect(view.container.textContent).toContain("LAN · From pairing");
    expect(view.button("Remove 100.101.1.2:47021")).toBeUndefined();
    act(() => view.button("Remove studio.tail1234.ts.net:47021")?.click());
    expect(view.props.onRemoveRoute).toHaveBeenCalledWith("studio.tail1234.ts.net:47021");
  });

  it("says why a typed route was refused and clears the field once one is saved", async () => {
    const onAddRoute = vi.fn(async (input: string) => (input === "8.8.8.8" ? ("public" as const) : null));
    using view = render({ onAddRoute });
    const input = view.container.querySelector('input[aria-label="Add a direct address"]') as HTMLInputElement;
    type(input, "8.8.8.8");
    await act(async () => view.button("Add")?.click());
    expect(view.container.querySelector('[role="alert"]')?.textContent).toBe("This phone dials only private, Tailscale and MagicDNS addresses.");
    type(input, "100.101.1.2");
    expect(view.container.querySelector('[role="alert"]')).toBeNull();
    await act(async () => view.button("Add")?.click());
    expect(onAddRoute).toHaveBeenLastCalledWith("100.101.1.2");
    expect(input.value).toBe("");
  });

  it("names its list Direct addresses, apart from the connection Routes card (#4776)", () => {
    using view = render({ diagnosis: { kind: "relay-only", reason: "no-candidates" } });
    const titles = Array.from(view.container.querySelectorAll("h2")).map((el) => el.textContent);
    expect(titles).toEqual(["Direct connection", "This computer's direct mode", "Direct addresses"]);
    expect(view.container.textContent).not.toMatch(/\broute\b/i);
    expect(view.container.textContent).toContain("Add a direct address below");
    expect(view.container.querySelector('input[aria-label="Add a direct address"]')).not.toBeNull();
  });

  it("shows a refusal above the address field, so the keyboard never covers it (#4775)", async () => {
    using view = render({ onAddRoute: vi.fn(async () => "public" as const) });
    const input = view.container.querySelector('input[aria-label="Add a direct address"]') as HTMLInputElement;
    type(input, "8.8.8.8");
    await act(async () => view.button("Add")?.click());
    const alert = view.container.querySelector('[role="alert"]');
    expect(alert).not.toBeNull();
    expect(alert!.compareDocumentPosition(input) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
});
