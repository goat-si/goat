import { useWebT } from "../../../../i18n/index.ts";
// Seam (lane F / Wave 6-W5): replaces v1 apps/web/src/components/chat/CodexArtifactTemplateCard.tsx @916b5ccc1b2.
// Renders Codex artifact template cards in assistant markdown with kind-specific iconography, template metadata,
// prompt preview, safe copy-prompt action, and optional onUse callback.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import { useRef, useState } from "react";
import {
  codexArtifactTemplatePresentationLabel,
  codexArtifactTemplateUsePrompt,
  type CodexArtifactTemplate,
  type CodexArtifactTemplateKind,
} from "@goat/shared/codexArtifactTemplates";
import {
  CheckIcon,
  CopyIcon,
  FileSpreadsheetIcon,
  FileTextIcon,
  GlobeIcon,
  ImageIcon,
  MailIcon,
  MessageSquareIcon,
  PresentationIcon,
  SparklesIcon,
  type IconComponent,
} from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { textDirection } from "../../../textDirection";

const ARTIFACT_TEMPLATE_ICON_BY_KIND = {
  document: FileTextIcon,
  presentation: PresentationIcon,
  spreadsheet: FileSpreadsheetIcon,
  site: GlobeIcon,
  "google-docs": FileTextIcon,
  "google-slides": PresentationIcon,
  "google-sheets": FileSpreadsheetIcon,
  image: ImageIcon,
  email: MailIcon,
  slack: MessageSquareIcon,
} satisfies Record<CodexArtifactTemplateKind, IconComponent>;

export function CodexArtifactTemplateCard(props: {
  readonly template: CodexArtifactTemplate;
  readonly onUse?: ((template: CodexArtifactTemplate) => void) | undefined;
}) {
  const t = useWebT();
  const Icon = ARTIFACT_TEMPLATE_ICON_BY_KIND[props.template.artifactKind] ?? FileTextIcon;
  const presentationLabel = codexArtifactTemplatePresentationLabel(props.template.artifactKind);
  const usePrompt = codexArtifactTemplateUsePrompt(props.template);
  const [copied, setCopied] = useState(false);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const handleCopyPrompt = () => {
    const clipboard = typeof navigator !== "undefined" ? navigator.clipboard : undefined;
    if (!clipboard?.writeText) return;
    void clipboard.writeText(usePrompt).then(
      () => {
        setCopied(true);
        if (timerRef.current !== null) clearTimeout(timerRef.current);
        timerRef.current = setTimeout(() => setCopied(false), 1_500);
      },
      () => {
        // Ignore clipboard errors when denied or unavailable.
      },
    );
  };

  const clearCopyTimer = (node: HTMLDivElement | null) => {
    if (node !== null) return;
    const timer = timerRef.current;
    if (timer !== null) {
      clearTimeout(timer);
      timerRef.current = null;
    }
  };

  return (
    <div
      ref={clearCopyTimer}
      role="group"
      aria-label={t("chat.templateAria", { name: props.template.displayName })}
      dir={textDirection(props.template.displayName)}
      data-chat-markdown-artifact-template=""
      className="my-[0.65rem] flex w-full min-w-0 items-center gap-3 rounded-xl border border-border/70 bg-card/60 px-3 py-2.5 text-foreground shadow-xs"
      data-artifact-kind={props.template.artifactKind}
      data-markdown-copy={`${props.template.displayName} (${presentationLabel})\n\n`}
      data-skill-name={props.template.skillName}
    >
      <div className="flex min-w-0 flex-1 items-center gap-3">
        <span className="relative flex size-9 shrink-0 items-center justify-center rounded-lg border border-border/70 bg-background text-muted-foreground shadow-xs">
          <Icon aria-hidden="true" className="size-5" />
          <span className="absolute -right-1 -bottom-1 flex size-4 items-center justify-center rounded-full border border-background bg-primary text-primary-foreground shadow-xs">
            <SparklesIcon aria-hidden="true" className="size-2.5" />
          </span>
        </span>
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm font-medium text-foreground">
            {props.template.displayName}
          </div>
          <div className="truncate text-xs text-muted-foreground">
            {presentationLabel} · ${props.template.skillName}
          </div>
          <div
            data-artifact-template-prompt=""
            className="mt-0.5 truncate text-2xs text-muted-foreground/80"
          >
            {usePrompt}
          </div>
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        <Button
          data-thread-find-ignore=""
          data-artifact-template-copy=""
          type="button"
          size="sm"
          variant="ghost"
          aria-label={t(copied ? "chat.templateCopied" : "chat.templateCopy", { name: props.template.displayName })}
          onClick={handleCopyPrompt}
        >
          {copied ? (
            <CheckIcon aria-hidden="true" className="size-3.5 text-success" />
          ) : (
            <CopyIcon aria-hidden="true" className="size-3.5" />
          )}
          <span>{t(copied ? "settings.account.copiedAction" : "settings.machines.detailsCopy")}</span>
        </Button>
        {props.onUse ? (
          <Button
            data-thread-find-ignore=""
            type="button"
            size="sm"
            variant="outline"
            className="shrink-0"
            onClick={() => props.onUse?.(props.template)}
          >
            {t("chat.templateUse")}
          </Button>
        ) : null}
      </div>
    </div>
  );
}
