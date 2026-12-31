import { AppsGridIcon, CloseGlyph } from "./GoatAppsIcons.tsx";
import "./appComposerChip.css";
import "../i18n/groups/goatApps.ts";
import { useWebT } from "../i18n/index.ts";
import { removeAppComposerChip, useAppComposerChips } from "./composerAppChips.ts";

export function AppComposerChipStrip(props: { readonly draftKey: string | null }) {
  const t = useWebT();
  const chips = useAppComposerChips(props.draftKey);
  if (chips.length === 0 || !props.draftKey) return null;
  const draftKey = props.draftKey;
  return (
    <div
      data-app-composer-chips="true"
      className="mb-2 flex max-w-full flex-wrap items-center gap-1.5"
      role="list"
      aria-label={t("goatApps.composerChips.aria")}
    >
      {chips.map((chip) => (
        <span
          key={chip.chipKey}
          role="listitem"
          data-app-composer-chip={chip.chipKey}
          data-app-id={chip.appId}
          className="goat-composer-app-chip"
        >
          <AppsGridIcon size={13} />
          <span className="font-semibold truncate">{chip.appId}</span>
          <span className="truncate font-medium">{chip.label}</span>
          {chip.summary ? (
            <span className="hidden truncate sm:inline">{chip.summary}</span>
          ) : null}
          <button
            type="button"
            aria-label={t("goatApps.composerChips.remove", { label: chip.label })}
            onClick={() => removeAppComposerChip(draftKey, chip.chipKey)}
          >
            <CloseGlyph size={12} />
          </button>
        </span>
      ))}
    </div>
  );
}
