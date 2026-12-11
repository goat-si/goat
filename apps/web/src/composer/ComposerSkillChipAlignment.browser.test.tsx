import { createRef } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { SkillDetailsPopover } from "../components/chat/SkillInlineText.tsx";
import { V1Boundary } from "../V1Boundary.tsx";
import { V1I18n } from "../i18n.tsx";
import { ComposerPromptEditor, type ComposerEditorHandle as V1ComposerEditorHandle } from "./ComposerPromptEditor.tsx";
import {
  createCapabilityChipAttrs,
  createMentionChipAttrs,
  createSkillChipAttrs,
} from "./composerChipNodes.tsx";

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

async function flushFrames(): Promise<void> {
  await document.fonts.ready;
  await new Promise<void>((resolve) => {
    requestAnimationFrame(() => requestAnimationFrame(() => resolve()));
  });
}

function midY(el: Element): number {
  const rect = el.getBoundingClientRect();
  return (rect.top + rect.bottom) / 2;
}

describe("Composer inline chip SVG vs label vertical alignment (real Chromium)", () => {
  it("aligns composer skill, mention, and capability chip SVGs optically with ContextChipLabel matching SkillInlineText", async () => {
    const host = document.createElement("div");
    host.style.width = "640px";
    host.style.padding = "24px";
    document.body.appendChild(host);
    const root = createRoot(host);
    cleanup = () => {
      root.unmount();
      host.remove();
    };

    const editorRef = createRef<V1ComposerEditorHandle>();
    root.render(
      <V1I18n>
        <V1Boundary>
          <div data-test-composer="">
            <ComposerPromptEditor
              ref={editorRef}
              value=""
              onChange={vi.fn()}
              onSubmit={vi.fn()}
              placeholder="Write a message"
            />
          </div>
          <p data-test-message="" className="mt-4 text-[14px] leading-[22px]">
            <SkillDetailsPopover label="loop" description="Run a loop">
              {null}
            </SkillDetailsPopover>
          </p>
        </V1Boundary>
      </V1I18n>,
    );
    await expect.poll(() => editorRef.current !== null).toBe(true);
    await flushFrames();

    editorRef.current!.insertChips([
      {
        type: "composer-skill",
        attrs: createSkillChipAttrs("loop", "loop"),
      },
      {
        type: "composer-mention",
        attrs: createMentionChipAttrs("README.md", "file"),
      },
      {
        type: "composer-capability",
        attrs: createCapabilityChipAttrs("browser"),
      },
    ]);
    await expect
      .poll(() => host.querySelector('[data-test-composer] [data-composer-skill-chip="true"] svg') !== null)
      .toBe(true);
    await flushFrames();

    const measureChip = (selector: string) => {
      const chip = host.querySelector<HTMLElement>(selector);
      expect(chip, `missing chip ${selector}`).not.toBeNull();
      const svg = chip!.querySelector("svg");
      const label = chip!.querySelector<HTMLElement>('[data-slot="context-chip-label"]');
      expect(svg, `missing svg in ${selector}`).not.toBeNull();
      expect(label, `missing label in ${selector}`).not.toBeNull();
      const svgMid = midY(svg!);
      const labelMid = midY(label!);
      return {
        svgMid,
        labelMid,
        delta: svgMid - labelMid,
        absDelta: Math.abs(svgMid - labelMid),
      };
    };

    const composerSkill = measureChip('[data-test-composer] [data-composer-skill-chip="true"]');
    const messageSkill = measureChip('[data-test-message] [data-context-chip-appearance="link"]');
    const composerMention = measureChip('[data-test-composer] [data-composer-mention-chip="true"]');
    const composerCapability = measureChip('[data-test-composer] [data-composer-capability-chip="true"]');

    expect(
      composerSkill.absDelta,
      `composer skill SVG midpoint delta=${composerSkill.delta.toFixed(2)}px (message delta=${messageSkill.delta.toFixed(2)}px)`,
    ).toBeLessThanOrEqual(1.5);
    expect(
      Math.abs(composerSkill.delta - messageSkill.delta),
      `composer skill (${composerSkill.delta.toFixed(2)}px) diverged from SkillInlineText (${messageSkill.delta.toFixed(2)}px)`,
    ).toBeLessThanOrEqual(0.5);
    expect(
      composerMention.absDelta,
      `composer mention SVG midpoint delta=${composerMention.delta.toFixed(2)}px`,
    ).toBeLessThanOrEqual(1.5);
    expect(
      composerCapability.absDelta,
      `composer capability SVG midpoint delta=${composerCapability.delta.toFixed(2)}px`,
    ).toBeLessThanOrEqual(1.5);
  });
});
