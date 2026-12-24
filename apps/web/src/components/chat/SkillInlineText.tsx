import { useWebT } from "../../i18n/index.ts";
// Seam (lane F, wp7 / message markdown): replaces v1 apps/web/src/components/chat/SkillInlineText.tsx.
// Lifted from GOAT 1 (origin/dev @905c3e48af9, SkillInlineText.tsx:1-133, with ContextChipPopover from
// contextChipParts.tsx:68-98): an installed `$skill` in message markdown is a skill chip (package icon, the skill's
// name) whose popover shows its description and opens its instructions. GOAT 2 adaptations: plain English strings
// in place of gt-react; the timeline passes the thread's composer catalog (seam/goat2/timeline/messageSkills.ts),
// so an unknown `$word` stays text. Code and links are left as written. Listed in docs/PROVENANCE.md.
import type { ScopedThreadRef, ServerProviderSkill } from "@goat2/contracts";
import { Children, cloneElement, isValidElement, type ReactNode } from "react";

import { formatProviderSkillDisplayName, matchInlineSkills } from "../../composer/inlineSkills";
import { openFileTab } from "../../rightPanel/openPanelTab";
import { usePanelThreadRef } from "../../rightPanel/panelThreadContext";
import { ContextChip, ContextChipLabel, type ContextChipKind } from "../ContextChip";
import { SKILL_CHIP_ICON_SVG } from "../composerInlineChip";
import { Button } from "../ui/button";
import { Popover, PopoverClose, PopoverPopup, PopoverTitle, PopoverTrigger } from "../ui/popover";

function SkillInlineText(props: {
  text: string;
  skills: ReadonlyArray<ServerProviderSkill>;
  threadRef: ScopedThreadRef | undefined;
}) {
  const nodes: ReactNode[] = [];
  let cursor = 0;

  for (const { start, end, skill, rawText } of matchInlineSkills(props.text, props.skills)) {
    if (start > cursor) {
      nodes.push(props.text.slice(cursor, start));
    }
    nodes.push(
      <SkillChip
        key={`${start}:${skill.name}`}
        skill={skill}
        rawText={rawText}
        threadRef={props.threadRef}
      />,
    );
    cursor = end;
  }

  if (cursor === 0) {
    return <>{props.text}</>;
  }
  if (cursor < props.text.length) {
    nodes.push(props.text.slice(cursor));
  }
  return <>{nodes}</>;
}

export function renderSkillInlineMarkdownChildren(
  children: ReactNode,
  skills: ReadonlyArray<ServerProviderSkill>,
  threadRef: ScopedThreadRef | undefined,
): ReactNode {
  if (skills.length === 0) return children;
  return Children.map(children, (child) => {
    if (typeof child === "string") {
      return <SkillInlineText text={child} skills={skills} threadRef={threadRef} />;
    }
    if (!isValidElement<{ children?: ReactNode; node?: { tagName?: string } }>(child)) {
      return child;
    }
    // Custom markdown components replace intrinsic types; check their hast tags.
    const markdownTagName = typeof child.type === "string" ? child.type : child.props.node?.tagName;
    if (markdownTagName === "code" || markdownTagName === "a") {
      return child;
    }
    if (!("children" in child.props)) {
      return child;
    }
    return cloneElement(
      child,
      undefined,
      renderSkillInlineMarkdownChildren(child.props.children, skills, threadRef),
    );
  });
}

function SkillChip(props: {
  skill: ServerProviderSkill;
  rawText: string;
  threadRef: ScopedThreadRef | undefined;
}) {
  const t = useWebT();
  const panelRef = usePanelThreadRef(props.threadRef);
  const label = formatProviderSkillDisplayName(props.skill);
  const description = props.skill.description?.trim() || props.skill.shortDescription?.trim();
  return (
    <SkillDetailsPopover label={label} description={description} copyMarkdown={props.rawText}>
      {props.threadRef && props.skill.path ? (
        <PopoverClose
          render={<Button variant="outline" size="sm" />}
          onClick={() => {
            if (props.threadRef)
              openFileTab(panelRef ?? props.threadRef, props.skill.path);
          }}
        >
          {t("chat.skillInstructions")}
        </PopoverClose>
      ) : null}
    </SkillDetailsPopover>
  );
}

export function SkillDetailsPopover(props: {
  label: string;
  description: string | null | undefined;
  copyMarkdown?: string;
  children: ReactNode;
}) {
  const t = useWebT();
  return (
    <ContextChipPopover
      kind="skill"
      icon={<SkillChipIcon />}
      label={props.label}
      accessibleLabel={t("chat.skillLabel", { label: props.label })}
      {...(props.copyMarkdown === undefined ? {} : { copyMarkdown: props.copyMarkdown })}
    >
      <div className="space-y-3 p-2 text-sm">
        <p className="font-medium">{props.label}</p>
        <p>{props.description || t("chat.skillNoDescription")}</p>
        {props.children}
      </div>
    </ContextChipPopover>
  );
}

function ContextChipPopover(props: {
  kind: ContextChipKind;
  icon: ReactNode;
  label: string;
  copyMarkdown?: string;
  accessibleLabel: string;
  children: ReactNode;
}) {
  const t = useWebT();
  return (
    <Popover>
      <PopoverTrigger
        render={
          <ContextChip
            kind={props.kind}
            render={<button type="button" />}
            aria-label={t("chat.showDetails", { label: props.accessibleLabel })}
            data-markdown-copy={props.copyMarkdown}
          />
        }
      >
        {props.icon}
        <ContextChipLabel>{props.label}</ContextChipLabel>
      </PopoverTrigger>
      <PopoverPopup side="top" width="lg" padding="compact">
        <PopoverTitle className="sr-only">{props.accessibleLabel}</PopoverTitle>
        {props.children}
      </PopoverPopup>
    </Popover>
  );
}

export function SkillChipIcon() {
  return (
    <span
      aria-hidden="true"
      className="contents"
      dangerouslySetInnerHTML={{ __html: SKILL_CHIP_ICON_SVG }}
    />
  );
}
