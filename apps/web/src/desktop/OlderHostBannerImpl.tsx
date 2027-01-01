import { Alert, AlertDescription } from "../components/ui/alert.tsx";
import { useWebT } from "../i18n/index.ts";
import { useDesktopUpdates } from "./desktopUpdates.ts";
import { olderHostWarning } from "./olderHostWarning.ts";

export interface OlderHostBannerImplProps {
  readonly host: string;
}

export function OlderHostBannerImpl({ host }: OlderHostBannerImplProps) {
  const { state } = useDesktopUpdates();
  const t = useWebT();
  const app = state?.currentVersion;
  if (!app || !olderHostWarning(host, app, "service")) return null;
  return (
    <div data-v1>
      <Alert>
        <AlertDescription>
          {t("desktop.olderHostService", {
            host: host.replace(/^(?:goat2-)?v/, ""),
            app: app.replace(/^(?:goat2-)?v/, ""),
          })}
        </AlertDescription>
      </Alert>
    </div>
  );
}
