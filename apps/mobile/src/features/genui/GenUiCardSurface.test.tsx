// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import type { GenUiCardSpec } from "@goat2/contracts-rs";
import { validateGenUiRelativePath } from "@goat2/client/genui";

const mocks = vi.hoisted(() => ({ width: 400, copy: vi.fn() }));

type NativeProps = {
  readonly children?: ReactNode;
  readonly testID?: string;
  readonly className?: string;
  readonly disabled?: boolean;
  readonly onPress?: () => void;
};

vi.mock("react-native", () => ({
  View: ({ children, testID, className }: NativeProps) => (
    <div data-testid={testID} data-class={className}>
      {children}
    </div>
  ),
  Pressable: ({ children, testID, className, disabled, onPress }: NativeProps) => (
    <button type="button" data-testid={testID} data-class={className} disabled={disabled} onClick={onPress}>
      {children}
    </button>
  ),
  ScrollView: ({ children, testID, className }: NativeProps) => (
    <div data-testid={testID} data-class={className}>
      {children}
    </div>
  ),
  useWindowDimensions: () => ({ width: mocks.width, height: 800, scale: 1, fontScale: 1 }),
}));

vi.mock("../../components/ui/AppText", () => ({
  AppText: ({ children, testID, className }: NativeProps) => (
    <span data-testid={testID} data-class={className}>
      {children}
    </span>
  ),
  AppTextInput: (props: {
    readonly value: string;
    readonly multiline: boolean;
    readonly editable: boolean;
    readonly placeholder?: string;
    readonly onChangeText: (value: string) => void;
    readonly onSubmitEditing: () => void;
  }) => {
    const shared = {
      value: props.value,
      placeholder: props.placeholder,
      disabled: !props.editable,
      onChange: (event: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) =>
        props.onChangeText(event.currentTarget.value),
      onKeyDown: (event: React.KeyboardEvent) => {
        if (event.key === "Enter") props.onSubmitEditing();
      },
    };
    return props.multiline ? <textarea {...shared} /> : <input {...shared} />;
  },
}));

vi.mock("../../i18n/safeGT", () => ({ useSafeGT: () => (source: string) => source }));
vi.mock("../../lib/copyTextWithHaptic", () => ({ copyTextWithHaptic: mocks.copy }));

import { GenUiCardHost } from "./GenUiCardHost";

function fullCard(): GenUiCardSpec {
  return {
    version: 1,
    cardId: "release-gate",
    title: "Release Gate",
    subtitle: "Native card",
    dismissible: true,
    initialState: { env: "staging", retries: 2, approved: true, notes: "Ready", activeTab: "controls" },
    bindings: [
      { kind: "value", nodeId: "input", stateKey: "notes", defaultValue: "" },
      { kind: "visibility", nodeId: "callout", stateKey: "approved", op: "truthy" },
      { kind: "disabled", nodeId: "send", stateKey: "approved", op: "falsy" },
      { kind: "text_template", nodeId: "summary", template: "Env {{env}} total={{total}}" },
      { kind: "computed", targetKey: "total", op: "sum", sourceKeys: ["retries"] },
    ],
    intents: {
      send: { kind: "send_prompt", promptTemplate: "Deploy {{env}}: {{notes}}" },
      submit: { kind: "submit_form", title: "Release approval", fields: ["env", "approved"] },
      setProd: { kind: "set_state", stateKey: "env", value: "production" },
      reset: { kind: "reset_state" },
      copy: { kind: "copy_text", textTemplate: "ENV={{env}}" },
      open: { kind: "open_file", relativePath: "src/index.ts", line: 12 },
      propose: { kind: "run_command_proposal", commandTemplate: "pnpm test {{env}}", rationale: "Check first" },
      dismiss: { kind: "dismiss" },
    },
    root: {
      type: "stack",
      id: "root",
      children: [
        { type: "heading", id: "heading", text: "Checks", level: 2 },
        { type: "text", id: "summary", text: "placeholder" },
        { type: "badge", id: "badge", label: "Zero egress", tone: "info" },
        {
          type: "grid",
          id: "grid",
          columns: 4,
          children: [
            { type: "metric", id: "metric", label: "Nodes", value: "22", unit: "types" },
            { type: "progress", id: "progress", value: 80, max: 100, label: "Readiness" },
          ],
        },
        { type: "divider", id: "divider", label: "Details" },
        { type: "spacer", id: "spacer", size: "compact" },
        {
          type: "section",
          id: "section",
          title: "Inspection",
          collapsible: true,
          defaultCollapsed: false,
          children: [
            { type: "key_value", id: "key_value", items: [{ key: "Protocol", value: "v1", mono: true }] },
            {
              type: "table",
              id: "table",
              caption: "Gate results",
              columns: [{ key: "gate", label: "Gate" }, { key: "ms", label: "ms", align: "end", numeric: true }],
              rows: [["contracts", "42"]],
            },
            { type: "code", id: "code", language: "sh", code: "pnpm test", copyable: true },
            { type: "callout", id: "callout", title: "Safe", body: "No remote content." },
            { type: "list", id: "list", style: "checklist", items: [{ text: "Checked", checked: true }] },
          ],
        },
        {
          type: "tabs",
          id: "tabs",
          stateKey: "activeTab",
          tabs: [
            {
              id: "controls",
              label: "Controls",
              children: [
                { type: "text_input", id: "input", label: "Notes", stateKey: "notes", submitIntentId: "send" },
                {
                  type: "select",
                  id: "select",
                  label: "Environment",
                  stateKey: "env",
                  options: [{ value: "staging", label: "Staging" }, { value: "production", label: "Production" }],
                },
                { type: "toggle", id: "toggle", label: "Approved", stateKey: "approved" },
                { type: "slider", id: "slider", label: "Retries", stateKey: "retries", min: 0, max: 5, step: 1 },
                {
                  type: "radio_group",
                  id: "radio_group",
                  label: "Track",
                  stateKey: "env",
                  options: [{ value: "staging", label: "Staging" }],
                },
                { type: "button", id: "send", label: "Send", intentId: "send", variant: "primary" },
              ],
            },
            { id: "other", label: "Other", children: [{ type: "text", id: "other-text", text: "Other" }] },
          ],
        },
        { type: "button", id: "submit", label: "Submit", intentId: "submit" },
        { type: "button", id: "set-prod", label: "Set production", intentId: "setProd" },
        { type: "button", id: "reset", label: "Reset", intentId: "reset" },
        { type: "button", id: "copy", label: "Copy", intentId: "copy" },
        { type: "button", id: "open", label: "Open", intentId: "open" },
        { type: "button", id: "propose", label: "Draft command", intentId: "propose" },
        { type: "button", id: "dismiss-intent", label: "Dismiss card", intentId: "dismiss" },
      ],
    },
  };
}

describe("mobile GenUI renderer", () => {
  let container: HTMLDivElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    mocks.width = 400;
    vi.clearAllMocks();
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  const render = async (element: ReactNode) => act(async () => root.render(element));
  const click = async (testId: string) => {
    const element = container.querySelector<HTMLButtonElement>(`[data-testid="${testId}"]`);
    expect(element).not.toBeNull();
    await act(async () => element?.click());
  };

  it("renders all 22 node kinds and evaluates all five binding kinds", async () => {
    await render(<GenUiCardHost code={JSON.stringify(fullCard())} isFinal />);
    const ids = [
      "stack-root", "section-section", "divider-divider", "spacer-spacer", "tabs-tabs",
      "heading-heading", "text-summary", "badge-badge", "metric-metric", "key_value-key_value",
      "table-table", "code-code", "progress-progress", "callout-callout", "list-list", "button-send",
      "text_input-input", "select-select", "toggle-toggle", "slider-slider", "radio_group-radio_group",
    ];
    for (const id of ids) {
      expect(container.querySelector(`[data-testid="genui-node-${id}"]`), id).not.toBeNull();
    }
    expect(container.querySelector('[data-testid="genui-node-text-summary"]')?.textContent).toBe("Env staging total=2");
    expect(container.querySelector('[data-testid="genui-node-callout-callout"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="genui-grid-grid-4"]')).not.toBeNull();
    expect(container.querySelector("iframe")).toBeNull();
    expect(container.querySelector('[data-testid="genui-node-button-send"]')?.getAttribute("data-class")).toContain("min-h-12");
  });

  it("clamps four requested columns to two at 379pt and restores four at 400pt", async () => {
    mocks.width = 379;
    await render(<GenUiCardHost code={JSON.stringify(fullCard())} isFinal />);
    expect(container.querySelector('[data-testid="genui-grid-grid-2"]')).not.toBeNull();
    mocks.width = 400;
    await render(<GenUiCardHost code={JSON.stringify(fullCard())} isFinal />);
    expect(container.querySelector('[data-testid="genui-grid-grid-4"]')).not.toBeNull();
  });

  it("fires all eight intents only from gestures and only drafts command proposals", async () => {
    const followUp = vi.fn();
    const prefill = vi.fn();
    const openFile = vi.fn();
    await render(
      <GenUiCardHost
        code={JSON.stringify(fullCard())}
        isFinal
        onFollowUp={followUp}
        onComposerPrefill={prefill}
        onOpenFile={openFile}
      />,
    );
    expect(followUp).not.toHaveBeenCalled();
    expect(prefill).not.toHaveBeenCalled();
    expect(openFile).not.toHaveBeenCalled();
    expect(mocks.copy).not.toHaveBeenCalled();

    await click("genui-node-button-propose");
    expect(prefill).toHaveBeenCalledWith("pnpm test staging");
    expect(followUp).not.toHaveBeenCalled();

    await click("genui-node-button-send");
    expect(followUp).toHaveBeenLastCalledWith("Deploy staging: Ready");
    await click("genui-node-button-submit");
    expect(followUp).toHaveBeenLastCalledWith("Release approval\n- env: staging\n- approved: true");
    await click("genui-node-button-open");
    expect(openFile).toHaveBeenCalledWith("src/index.ts", 12);
    await click("genui-node-button-copy");
    expect(mocks.copy).toHaveBeenCalledWith("ENV=staging", { target: "GenUI card", feedback: "selection" });

    await click("genui-node-button-set-prod");
    expect(container.querySelector('[data-testid="genui-node-text-summary"]')?.textContent).toBe("Env production total=2");
    await click("genui-node-button-reset");
    expect(container.querySelector('[data-testid="genui-node-text-summary"]')?.textContent).toBe("Env staging total=2");
    await click("genui-node-button-dismiss-intent");
    expect(container.querySelector('[data-testid="genui-card-dismissed"]')).not.toBeNull();
    await click("genui-card-restore");
    expect(container.querySelector('[data-testid="genui-card-release-gate"]')).not.toBeNull();
  });

  it("disables intents the screen cannot carry out instead of leaving dead buttons", async () => {
    await render(<GenUiCardHost code={JSON.stringify(fullCard())} isFinal />);
    const button = (id: string) =>
      container.querySelector<HTMLButtonElement>('[data-testid="genui-node-button-' + id + '"]');
    for (const id of ["send", "submit", "propose", "open"]) {
      expect(button(id)?.disabled, id).toBe(true);
    }
    // Card-local intents still work without any screen callback.
    for (const id of ["copy", "set-prod", "reset", "dismiss-intent"]) {
      expect(button(id)?.disabled, id).toBe(false);
    }
  });

  it("submits a text input intent from its submit handler", async () => {
    const followUp = vi.fn();
    await render(<GenUiCardHost code={JSON.stringify(fullCard())} isFinal onFollowUp={followUp} />);
    const input = container.querySelector<HTMLInputElement>("input");
    expect(input).not.toBeNull();
    await act(async () => {
      input?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    });
    expect(followUp).toHaveBeenCalledWith("Deploy staging: Ready");
  });

  it("holds a noninteractive last-valid streaming preview and discards it on invalid final JSON", async () => {
    const followUp = vi.fn();
    const prefill = vi.fn();
    const code = JSON.stringify(fullCard());
    await render(
      <GenUiCardHost
        code={code}
        isFinal={false}
        onFollowUp={followUp}
        onComposerPrefill={prefill}
        fallback={<div data-testid="genui-fallback">read-only code</div>}
      />,
    );
    expect(container.querySelector('[data-testid="genui-card-release-gate"]')).not.toBeNull();
    expect(followUp).not.toHaveBeenCalled();
    expect(prefill).not.toHaveBeenCalled();

    await render(
      <GenUiCardHost
        code='{"version":1'
        isFinal={false}
        onFollowUp={followUp}
        onComposerPrefill={prefill}
        fallback={<div data-testid="genui-fallback">read-only code</div>}
      />,
    );
    expect(container.querySelector('[data-testid="genui-card-release-gate"]')).not.toBeNull();
    expect(followUp).not.toHaveBeenCalled();
    expect(prefill).not.toHaveBeenCalled();
    await click("genui-node-button-send");
    expect(followUp).not.toHaveBeenCalled();

    await render(
      <GenUiCardHost
        code="not-json"
        isFinal
        onFollowUp={followUp}
        onComposerPrefill={prefill}
        fallback={<div data-testid="genui-fallback">read-only code</div>}
      />,
    );
    expect(container.querySelector('[data-testid="genui-card-release-gate"]')).toBeNull();
    expect(container.querySelector('[data-testid="genui-fallback"]')).not.toBeNull();
  });

  it.each(["../x", "/etc/passwd", "file:x", "mailto:x"])("rejects unsafe open_file path %s", async (relativePath) => {
    expect(() => validateGenUiRelativePath(relativePath)).toThrow();
    const openFile = vi.fn();
    const card = fullCard();
    card.intents = { ...card.intents, open: { kind: "open_file", relativePath } };
    await render(
      <GenUiCardHost
        code={JSON.stringify(card)}
        isFinal
        onOpenFile={openFile}
        fallback={<div data-testid="genui-fallback">read-only code</div>}
      />,
    );
    expect(container.querySelector('[data-testid="genui-fallback"]')).not.toBeNull();
    expect(openFile).not.toHaveBeenCalled();
  });
});
