// Use the same primitives as Goal. The attached slot keeps the run controls visible
// even when the other composer notices are collapsed.
import type { ReactNode } from "react";
import { ComposerBanner } from "../components/chat/ComposerBanner";
import { PersistenceIcon } from "../providers/PersistenceToggle.tsx";

export function persistenceComposerBanner(props: {
  readonly threadId: string;
  readonly label: string;
  readonly state: string;
  readonly paused: boolean;
  readonly alert: string | null;
  readonly actions: ReactNode;
}) {
  return (
    <ComposerBanner.Attachment key={`persistence-${props.threadId}`} data-persistence-banner="">
      <ComposerBanner.Root data-persistence-status="" placement="attached" density="comfortable" variant={props.alert ? "warning" : "default"}>
        <ComposerBanner.Row layout="inline">
          <ComposerBanner.Icon className="h-(--composer-banner-icon-column) self-start">
            <PersistenceIcon paused={props.paused} />
          </ComposerBanner.Icon>
          <ComposerBanner.Content>
            <span role="status" className="min-w-0 font-medium leading-7 wrap-anywhere sm:leading-6">
              {props.label}
              <span aria-hidden> · </span>
              <span className="inline-block max-w-full">{props.state}</span>
            </span>
          </ComposerBanner.Content>
          {props.actions && <ComposerBanner.Actions>{props.actions}</ComposerBanner.Actions>}
        </ComposerBanner.Row>
        {props.alert && (
          <ComposerBanner.Body role="alert" className="pb-1 text-muted-foreground">{props.alert}</ComposerBanner.Body>
        )}
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  );
}
