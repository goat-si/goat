import { useSyncExternalStore } from "react";
import { ComposerBanner } from "../components/chat/ComposerBanner.tsx";
import { ListPlusIcon } from "../components/solar/index.tsx";
import { useWebT } from "../i18n/index.ts";
import { readPendingTopSection, setPendingTopSection, usePendingTopSectionInComposer } from "./newThreadSection.ts";
import { readTopSections, subscribeTopSections } from "./topSections.ts";

/** The new-thread composer's note that the thread it starts joins a top section (#6109), with a way out. */
export function NewThreadSectionBanner() {
  const t = useWebT();
  const pending = usePendingTopSectionInComposer();
  const state = useSyncExternalStore(subscribeTopSections, readTopSections, readTopSections);
  const section = pending === null ? undefined : state.sections.find(item => item.id === pending);
  if (!section) return null;
  return (
    <ComposerBanner.Root data-new-thread-section={section.id}>
      <ComposerBanner.Row>
        <ComposerBanner.Icon><ListPlusIcon /></ComposerBanner.Icon>
        <ComposerBanner.Content className="text-muted-foreground">
          <span role="status" className="min-w-0 truncate">{t("sidebar.sections.newThreadBanner", { title: section.title })}</span>
          <ComposerBanner.Separator />
          <button type="button" data-new-thread-section-skip=""
            onClick={() => { if (readPendingTopSection() === section.id) setPendingTopSection(null); }}
            className="shrink-0 cursor-pointer rounded-xs underline underline-offset-2 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
            {t("sidebar.sections.dontAdd")}
          </button>
        </ComposerBanner.Content>
      </ComposerBanner.Row>
    </ComposerBanner.Root>
  );
}
