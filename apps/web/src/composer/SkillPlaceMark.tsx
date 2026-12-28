// How a "$", "@" or "/" row shows where its skill comes from: the harness's own mark, and a quiet line of plugin, place and
// how many other places have the same skill.
import { ProviderGlyph } from "@goat2/provider-icons";
import { ProviderDriverKind } from "@goat2/contracts";
import type { SkillSourceKind } from "@goat2/client";
import { BlocksIcon, FolderIcon, LayersIcon, SlidersHorizontalIcon, StarIcon, type IconComponent } from "../components/solar";
import { renderProviderGlyph } from "../components/chat/ProviderInstanceIcon.tsx";
import { CursorIcon } from "../components/Icons.tsx";
import { Badge } from "../components/ui/badge";
import { useWebT } from "../i18n/index.ts";
import { PRESETS } from "../providers/catalogMeta.ts";
import { skillPlace, skillPlaceLabel, type SkillPlace } from "./skillHarness.ts";

const SHARED_ICONS: Readonly<Record<string, IconComponent>> = { workspace: FolderIcon, goat: StarIcon, agents: LayersIcon, builtIn: SlidersHorizontalIcon };
/** Marks drawn in brand colors, which only ProviderGlyph fills. */
const BRAND_MARKS: ReadonlySet<string> = new Set(["antigravity", "claude", "codex"]);
/** Harnesses that share the mark of another driver kind. */
const MARK_DRIVER: ReadonlyMap<string, string> = new Map([["opencode2", "opencode"], ["devin", "devinCloud"]]);

/** The mark of one place, 14 px. A harness without a mark gets the neutral provider glyph, never initials. */
export function SkillPlaceMark({ place }: { readonly place: SkillPlace }) {
  const Shared = Object.hasOwn(SHARED_ICONS, place) ? SHARED_ICONS[place] : undefined;
  if (Shared) return <Shared className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />;
  if (place === "cursor") return <CursorIcon className="size-3.5 shrink-0" aria-hidden="true" />;
  const preset = PRESETS.find((entry) => entry.id === place);
  if (preset) return <img src={preset.iconUrl} alt="" className="size-3.5 shrink-0" />;
  return (
    <span data-skill-harness-mark={place} className="inline-flex size-3.5 shrink-0 items-center justify-center" aria-hidden="true">
      {BRAND_MARKS.has(place) ? <ProviderGlyph driver={place} size={14} /> : renderProviderGlyph({ driverKind: ProviderDriverKind.make(MARK_DRIVER.get(place) ?? place), x: 0, y: 0, size: 14 })}
    </span>
  );
}

function placeName(place: SkillPlace, t: ReturnType<typeof useWebT>): string {
  if (place === "workspace") return t("details.workspace");
  if (place === "agents") return t("settings.group.agents");
  if (place === "builtIn") return t("composer.sourceBuiltIn");
  return skillPlaceLabel(place);
}

export interface SkillOriginProps {
  readonly source: SkillSourceKind;
  readonly harnessId?: string | undefined;
  readonly pluginName?: string | undefined;
  readonly alsoIn?: ReadonlyArray<SkillPlace> | undefined;
}

/** The end of a skill row. Plugin and "+N" show only when there is something to say. */
export function SkillOrigin({ source, harnessId, pluginName, alsoIn }: SkillOriginProps) {
  const t = useWebT();
  const place = skillPlace({ source, harnessId });
  const others = alsoIn && alsoIn.length > 0 ? t("composer.alsoIn", { sources: alsoIn.map((other) => placeName(other, t)).join(", ") }) : null;
  return (
    <span className="ms-auto flex min-w-0 shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
      {pluginName ? (
        <span data-skill-plugin="" title={pluginName} className="flex max-w-32 min-w-0 items-center gap-1 max-sm:hidden">
          <BlocksIcon className="size-3 shrink-0" aria-hidden="true" />
          <span className="truncate">{pluginName}</span>
        </span>
      ) : null}
      <Badge size="sm" variant="secondary" data-skill-source-badge={place}>
        {placeName(place, t)}
      </Badge>
      {others && alsoIn ? (
        <span data-skill-also-in="" title={others} className="tabular-nums">
          <span aria-hidden="true">+{alsoIn.length}</span>
          <span className="sr-only">{others}</span>
        </span>
      ) : null}
    </span>
  );
}
