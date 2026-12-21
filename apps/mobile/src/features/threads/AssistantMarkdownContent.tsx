import type { EnvironmentId } from "@goat2/contracts";
import type { CodexArtifactTemplate } from "@goat2/client/codex-artifact-templates";
import { memo, useMemo } from "react";

import { useUniwindTheme } from "../../lib/useUniwindTheme";
import type {
  MarkdownImageRenderer,
  SelectableMarkdownSkill,
} from "../../native/SelectableMarkdownText";
import { withChipIcon } from "../../native/useEnrichedLinkVariants";
import { useContextChipIcons, useLiveThreadLinkLabels } from "../../state/entities";
import {
  AssistantMarkdownBlocks,
  type MarkdownLinkHandlers,
  type MarkdownStyleSet,
} from "./AssistantMarkdownBlocks";

export const AssistantMarkdownContent = memo(function AssistantMarkdownContent(props: {
  readonly markdown: string;
  readonly streaming?: boolean | undefined;
  /** Reference definitions of the whole reply, when this is one chunk of it. */
  readonly definitions?: ReadonlyArray<string> | undefined;
  /** GenUI cards and source bytes this chunk may still render, when the reply is chunked. */
  readonly genUiCards?: number | undefined;
  readonly genUiBytes?: number | undefined;
  readonly environmentId: EnvironmentId;
  readonly markdownStyles: MarkdownStyleSet;
  readonly linkHandlers: MarkdownLinkHandlers;
  readonly onUseArtifactTemplate?: ((template: CodexArtifactTemplate) => void) | undefined;
  readonly renderImage: MarkdownImageRenderer;
  readonly skills?: ReadonlyArray<SelectableMarkdownSkill> | undefined;
}) {
  const iconSubtleColor = useUniwindTheme()["--color-icon-subtle"];
  const lookupOptions = props.streaming ? { disabled: true } : undefined;
  const liveMarkdown = useLiveThreadLinkLabels(props.markdown, props.environmentId, lookupOptions);
  const threadIcons = useContextChipIcons(
    props.environmentId,
    liveMarkdown,
    undefined,
    lookupOptions,
  );
  const linkHandlers: MarkdownLinkHandlers = useMemo(
    () => ({
      ...props.linkHandlers,
      linkCustomization: (href) =>
        withChipIcon(props.linkHandlers.linkCustomization?.(href), threadIcons.get(href)),
    }),
    [props.linkHandlers, threadIcons],
  );

  const genUiBudget = useMemo(
    () =>
      props.genUiCards === undefined || props.genUiBytes === undefined
        ? undefined
        : { cards: props.genUiCards, bytes: props.genUiBytes },
    [props.genUiCards, props.genUiBytes],
  );

  return (
    <AssistantMarkdownBlocks
      markdown={liveMarkdown}
      streaming={props.streaming}
      definitions={props.definitions}
      genUiBudget={genUiBudget}
      iconSubtleColor={iconSubtleColor}
      markdownStyles={props.markdownStyles}
      linkHandlers={linkHandlers}
      onUseArtifactTemplate={props.onUseArtifactTemplate}
      renderImage={props.renderImage}
      skills={props.skills}
    />
  );
});
