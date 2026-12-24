import { useLayoutEffect, useRef, useState, type ReactNode } from "react";

import { InlineButton } from "../ui/button";
import { observeResize } from "~/lib/observeResize";
import { useWebT } from "~/i18n/index";

/** The hero's type (DESIGN.md §5.2: 22/30, 600), in rem so it follows the person's interface text size. */
export const DRAFT_HERO_HEADING_CLASS =
  "w-full text-center font-semibold text-[1.375rem]/[1.875rem] text-foreground tracking-tight";

/**
 * The project picker of the hero: plain text without a fill at rest, the tone's fill on hover and while open.
 * The sentence takes the padding back with -mx-1 around the picker, so the words keep their normal space.
 */
export const DRAFT_HERO_PROJECT_CLASS = "bg-transparent px-1";

/**
 * "What do you need done in <project>?", where the catalog's {project} says where each language puts the picker. When
 * the whole sentence does not fit on one line, the short question stands above the picker, which truncates on its own
 * line, so no language is left with half a sentence around a long name.
 */
export function DraftHeroProjectHeading({
  children,
  projectName,
}: {
  children: ReactNode;
  projectName: string;
}) {
  const t = useWebT();
  const [before = "", after = ""] = t("newThread.hero.question").split("{project}");
  const containerRef = useRef<HTMLDivElement>(null);
  const inlineRef = useRef<HTMLSpanElement>(null);
  const [fitsInline, setFitsInline] = useState(false);

  useLayoutEffect(() => {
    const container = containerRef.current;
    const inline = inlineRef.current;
    if (!container || !inline) return;

    // Measure the full inline heading independently of its current layout, so
    // moving the name below it cannot make the fit check oscillate.
    const update = () =>
      setFitsInline(
        inline.getBoundingClientRect().width <= container.getBoundingClientRect().width,
      );
    update();
    return observeResize([container, inline], update);
  }, []);

  return (
    <div ref={containerRef} className="group/draft-hero relative w-full" data-inline={fitsInline}>
      <span
        aria-hidden="true"
        className="pointer-events-none invisible absolute inset-x-0 top-0 h-0 overflow-hidden"
      >
        <span
          ref={inlineRef}
          className={`${DRAFT_HERO_HEADING_CLASS} flex w-max items-baseline whitespace-pre`}
        >
          <span>{before}</span>
          <span className="-mx-1">
            <InlineButton
              tone="pickerMuted"
              render={<span />}
              className={`${DRAFT_HERO_PROJECT_CLASS} font-semibold`}
            >
              {projectName}
              <span className="size-[0.65em] shrink-0" />
            </InlineButton>
          </span>
          <span>{after}</span>
        </span>
      </span>
      <h1
        className={`${DRAFT_HERO_HEADING_CLASS} flex flex-col items-center justify-center group-data-[inline=true]/draft-hero:flex-row group-data-[inline=true]/draft-hero:items-baseline`}
      >
        <span className="max-w-full group-data-[inline=true]/draft-hero:shrink-0 group-data-[inline=true]/draft-hero:whitespace-pre">
          {fitsInline ? before : t("newThread.hero.questionPlain")}
        </span>
        <span className="-mx-1 flex min-w-0 max-w-full items-baseline justify-center">{children}</span>
        {fitsInline && after ? <span className="shrink-0 whitespace-pre">{after}</span> : null}
      </h1>
    </div>
  );
}
