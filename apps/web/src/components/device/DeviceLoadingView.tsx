import type { ReactNode } from "react";
import { SmartphoneIcon as Smartphone } from "~/components/solar";

import { Spinner } from "~/components/ui/spinner";
import "../../i18n/groups/surfaceView.ts";
import { useWebT } from "../../i18n/index.ts";

/** The centered phone tile that stands in for a device picture. */
export function DeviceLoadingFrame(props: { readonly role: "alert" | "status"; readonly children: ReactNode }) {
  return (
    <div role={props.role} className="flex size-full items-center justify-center bg-background px-6 py-10">
      <div className="flex max-w-sm flex-col items-center gap-3 text-center">
        <div className="grid size-12 place-items-center rounded-xl border bg-muted/30">
          <Smartphone className="size-6 text-muted-foreground" />
        </div>
        {props.children}
      </div>
    </div>
  );
}

export function DeviceLoadingView(props: {
  readonly name: string;
  readonly description?: string;
  readonly stage: "opening" | "stream";
  readonly message: string;
  readonly error?: boolean;
  readonly children?: ReactNode;
}) {
  const t = useWebT();
  return (
    <DeviceLoadingFrame role={props.error ? "alert" : "status"}>
      <div className="space-y-1">
        <p className="text-sm font-medium">{props.name}</p>
        {props.description ? (
          <p className="text-xs text-muted-foreground">{props.description}</p>
        ) : null}
      </div>
      <div className="flex items-center gap-2 text-xs text-muted-foreground">
        {!props.error ? <Spinner size="xs" /> : null}
        <span>{props.message}</span>
      </div>
      {props.children}
      {!props.error ? (
        <div
          className="flex w-24 gap-1"
          aria-label={
            props.stage === "opening" ? t("surfaceView.stepOpen") : t("surfaceView.stepVideo")
          }
        >
          <span className="h-1 flex-1 rounded-full bg-foreground/60" />
          <span
            className={`h-1 flex-1 rounded-full ${props.stage === "stream" ? "bg-foreground/60" : "bg-muted"}`}
          />
        </div>
      ) : null}
    </DeviceLoadingFrame>
  );
}
