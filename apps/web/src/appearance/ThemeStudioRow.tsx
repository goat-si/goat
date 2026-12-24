// Settings > Appearance row that opens the Theme Studio. The studio is one dynamic import, fetched when a person points at,
// focuses or presses the button. A chunk that did not load says so here.
import { useState } from "react";
import { Button } from "../components/ui/button";
import { SettingsRow } from "../components/settings/settingsLayout";
import { isSafeAppearance } from "../appearanceSafeMode.ts";
import { useWebT } from "../i18n/index.ts";

const load = () => import("./studio/openThemeStudio.tsx");
const prefetch = () => void load().catch(() => undefined);

export function ThemeStudioRow() {
  const webT = useWebT();
  const [failed, setFailed] = useState(false);
  // Safe mode shows no custom part, so there is nothing to try here until the person leaves it.
  if (isSafeAppearance()) return null;
  return (
    <SettingsRow
      id="theme-studio"
      title={webT("settings.appearance.studio.title")}
      description={webT("settings.appearance.studio.description")}
      status={failed ? webT("app.chunkLoadFailed") : null}
      control={
        <Button
          type="button"
          variant="outline"
          size="compact"
          data-open-theme-studio=""
          onPointerEnter={prefetch}
          onFocus={prefetch}
          onClick={() => {
            void load().then(
              ({ openThemeStudio }) => {
                setFailed(false);
                openThemeStudio();
              },
              () => setFailed(true),
            );
          }}
        >
          {webT("settings.appearance.studio.open")}
        </Button>
      }
    />
  );
}
