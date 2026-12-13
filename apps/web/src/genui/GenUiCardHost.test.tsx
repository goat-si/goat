// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import { LiveVisualFollowUpContext } from "../components/chat/liveVisualFollowUp.ts";
import { GenUiCardHost } from "./GenUiCardHost.tsx";

function fullGenUiPayload(): string {
  return JSON.stringify({
    version: 1,
    cardId: "release-check",
    title: "Release Checklist",
    subtitle: "Interactive zero-egress card",
    dismissible: true,
    initialState: {
      env: "staging",
      retries: 2,
      ready: true,
      notes: "All clear",
      tab: "controls",
    },
    bindings: [
      { kind: "value", nodeId: "inp-notes", stateKey: "notes", defaultValue: "" },
      { kind: "visibility", nodeId: "cal-ready", stateKey: "ready", op: "truthy" },
      { kind: "disabled", nodeId: "btn-send", stateKey: "ready", op: "falsy" },
      { kind: "text_template", nodeId: "txt-live", template: "Deploying {{env}} (retries={{retries}}, total={{total}})" },
      { kind: "computed", targetKey: "total", op: "sum", sourceKeys: ["retries"] },
    ],
    intents: {
      send: { kind: "send_prompt", promptTemplate: "Deploy {{env}}: {{notes}}" },
      submit: { kind: "submit_form", title: "Release", fields: ["env", "ready"] },
      setProd: { kind: "set_state", stateKey: "env", value: "prod" },
      reset: { kind: "reset_state" },
      copy: { kind: "copy_text", textTemplate: "env={{env}}" },
      open: { kind: "open_file", relativePath: "crates/goat2-contracts/src/genui.rs", line: 10 },
      propose: { kind: "run_command_proposal", commandTemplate: "pnpm check:ratchets", rationale: "Check gates" },
      dismiss: { kind: "dismiss" },
    },
    root: {
      type: "stack",
      id: "root",
      direction: "vertical",
      gap: "default",
      children: [
        { type: "heading", id: "h1", text: "Overview", level: 2 },
        { type: "text", id: "txt-live", text: "Initial", style: "body", tone: "neutral" },
        { type: "badge", id: "b1", label: "Zero egress", tone: "info" },
        {
          type: "grid",
          id: "g1",
          columns: 2,
          gap: "compact",
          children: [
            { type: "metric", id: "m1", label: "Nodes", value: "22", delta: "+22", unit: "types" },
            { type: "progress", id: "p1", value: 90, max: 100, label: "Coverage" },
          ],
        },
        { type: "divider", id: "d1", label: "Details" },
        { type: "spacer", id: "sp1", size: "compact" },
        {
          type: "section",
          id: "sec1",
          title: "Specs",
          collapsible: true,
          children: [
            { type: "key_value", id: "kv1", items: [{ key: "Mode", value: "CSP-safe", mono: true }] },
            {
              type: "table",
              id: "tb1",
              columns: [
                { key: "k", label: "Key" },
                { key: "v", label: "Value", numeric: true },
              ],
              rows: [["Nodes", "22"]],
            },
            { type: "code", id: "cd1", language: "sh", code: "pnpm check:ratchets", copyable: true },
            { type: "callout", id: "cal-ready", title: "Ready", body: "No network egress.", tone: "neutral" },
            { type: "list", id: "ls1", style: "checklist", items: [{ text: "Verified", checked: true }] },
          ],
        },
        {
          type: "tabs",
          id: "tabs1",
          stateKey: "tab",
          tabs: [
            {
              id: "controls",
              label: "Controls",
              children: [
                { type: "text_input", id: "inp-notes", label: "Notes", stateKey: "notes", submitIntentId: "send" },
                {
                  type: "select",
                  id: "sel-env",
                  label: "Env",
                  stateKey: "env",
                  options: [
                    { value: "staging", label: "Staging" },
                    { value: "prod", label: "Prod" },
                  ],
                },
                { type: "toggle", id: "tog-ready", label: "Ready", stateKey: "ready" },
                { type: "slider", id: "sld-ret", label: "Retries", stateKey: "retries", min: 0, max: 5, step: 1 },
                {
                  type: "radio_group",
                  id: "rad-env",
                  label: "Track",
                  stateKey: "env",
                  options: [{ value: "staging", label: "Staging" }],
                },
                {
                  type: "stack",
                  id: "actions",
                  direction: "horizontal",
                  gap: "compact",
                  children: [
                    { type: "button", id: "btn-send", label: "Deploy", intentId: "send", variant: "primary" },
                    { type: "button", id: "btn-open", label: "Open Spec", intentId: "open", variant: "secondary" },
                    { type: "button", id: "btn-propose", label: "Propose Cmd", intentId: "propose", variant: "ghost" },
                  ],
                },
              ],
            },
          ],
        },
      ],
    },
  });
}

describe("GenUiCardHost", () => {
  it("renders all 22 node types, evaluates 5 bindings, and dispatches intents with zero iframes or scripts", () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const onFollowUp = vi.fn();
    const onOpenFile = vi.fn();

    act(() => {
      root.render(
        <GenUiCardHost
          code={fullGenUiPayload()}
          isFinal
          canOperateHost
          canOpenFiles
          onFollowUp={onFollowUp}
          onOpenFile={onOpenFile}
        />,
      );
    });

    expect(container.querySelectorAll("iframe, script")).toHaveLength(0);
    expect(container.querySelector('[data-genui-id="txt-live"]')?.textContent).toBe(
      "Deploying staging (retries=2, total=2)",
    );
    expect(container.querySelector('[data-genui-id="cal-ready"]')).not.toBeNull();

    // Toggle ready off -> hides callout (visibility binding) & disables Deploy button (disabled binding)
    const toggle = container.querySelector<HTMLInputElement>('[data-genui-id="tog-ready"] input[type="checkbox"]');
    expect(toggle?.checked).toBe(true);
    act(() => {
      toggle?.click();
    });
    expect(container.querySelector('[data-genui-id="cal-ready"]')).toBeNull();
    const sendBtn = container.querySelector<HTMLButtonElement>('[data-genui-id="btn-send"]');
    expect(sendBtn?.disabled).toBe(true);

    // Toggle back on & click Deploy, Open Spec, Propose Cmd
    act(() => {
      toggle?.click();
    });
    expect(sendBtn?.disabled).toBe(false);
    act(() => {
      sendBtn?.click();
      container.querySelector<HTMLButtonElement>('[data-genui-id="btn-open"]')?.click();
      container.querySelector<HTMLButtonElement>('[data-genui-id="btn-propose"]')?.click();
    });
    expect(onFollowUp).toHaveBeenCalledWith("Deploy staging: All clear");
    expect(onOpenFile).toHaveBeenCalledWith("crates/goat2-contracts/src/genui.rs", 10);
    expect(onFollowUp).toHaveBeenCalledWith(expect.stringContaining("pnpm check:ratchets"));

    act(() => {
      root.unmount();
    });
    container.remove();
  });

  it("falls back cleanly when a final payload violates zero-egress rules", () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    const malicious = JSON.stringify({
      version: 1,
      cardId: "bad",
      title: "Load https://evil.example/track.gif",
      root: { type: "divider", id: "d1" },
    });

    act(() => {
      root.render(
        <GenUiCardHost
          code={malicious}
          isFinal
          fallback={<pre data-fallback="true">raw</pre>}
        />,
      );
    });

    expect(container.querySelector('[data-genui-card="true"]')).toBeNull();
    expect(container.querySelector('[data-fallback="true"]')).not.toBeNull();

    act(() => {
      root.unmount();
    });
    container.remove();
  });

  it("disables inline code copy while streaming and routes follow-ups via LiveVisualFollowUpContext", () => {
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const ctxFollowUp = vi.fn();
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });

    act(() => {
      root.render(
        <LiveVisualFollowUpContext value={ctxFollowUp}>
          <GenUiCardHost code={fullGenUiPayload()} isFinal={false} canOperateHost />
        </LiveVisualFollowUpContext>,
      );
    });
    const streamingCopy = container.querySelector<HTMLButtonElement>('[data-genui-code-copy="cd1"]');
    expect(streamingCopy?.disabled).toBe(true);
    act(() => {
      streamingCopy?.click();
    });
    expect(writeText).not.toHaveBeenCalled();

    act(() => {
      root.render(
        <LiveVisualFollowUpContext value={ctxFollowUp}>
          <GenUiCardHost code={fullGenUiPayload()} isFinal canOperateHost />
        </LiveVisualFollowUpContext>,
      );
    });
    const sendBtn = container.querySelector<HTMLButtonElement>('[data-genui-id="btn-send"]');
    expect(sendBtn).not.toBeNull();
    act(() => {
      sendBtn?.click();
    });
    expect(ctxFollowUp).toHaveBeenCalledWith({
      prompt: "Deploy staging: All clear",
      title: undefined,
    });

    act(() => {
      root.unmount();
    });
    container.remove();
  });
});
