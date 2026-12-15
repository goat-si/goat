// The thread's persistence status, drawn with the composer banner primitives the Goal banner uses
// (GOAT 1 ThreadActivityBanners goalBannerItem @916b5ccc1b2, rendered by ComposerBannerStack).
// It is mounted in the stack's attached slot so its run controls stay visible when the stack folds
// other notices (Goal, start hold, usage) behind its peek.
import { ComposerBanner } from "../components/chat/ComposerBanner";
import { Button } from "../components/ui/button";
import { PersistenceIcon } from "../providers/PersistenceToggle.tsx";

export interface PersistenceBannerAction {
  readonly key: "pause" | "resume" | "stop";
  readonly label: string;
  readonly disabled: boolean;
  readonly onClick: () => void;
}

export function PersistenceComposerBanner(props: {
  readonly label: string;
  readonly state: string;
  readonly alert?: string | null;
  readonly actions: ReadonlyArray<PersistenceBannerAction>;
}) {
  return (
    <ComposerBanner.Attachment data-persistence-banner="">
      <ComposerBanner.Root data-persistence-status="" placement="attached" density="comfortable" variant={props.alert ? "warning" : "default"}>
        <ComposerBanner.Row layout="inline">
          <ComposerBanner.Icon className="h-(--composer-banner-icon-column) self-start">
            <PersistenceIcon />
          </ComposerBanner.Icon>
          <ComposerBanner.Content className="whitespace-nowrap">
            {/* The label gives way before the state, so a narrow composer still says what the mode is doing. */}
            <span role="status" className="flex min-w-0 items-baseline font-medium leading-7 sm:leading-6">
              <span className="min-w-0 truncate">{props.label}</span>
              <span className="min-w-0 shrink-[0.2] truncate" title={props.state}>{` · ${props.state}`}</span>
            </span>
          </ComposerBanner.Content>
          {props.actions.length > 0 ? (
            <ComposerBanner.Actions>
              {props.actions.map((action) => (
                <Button key={action.key} size="xs" variant="ghost" disabled={action.disabled} onClick={action.onClick}>
                  {action.label}
                </Button>
              ))}
            </ComposerBanner.Actions>
          ) : null}
        </ComposerBanner.Row>
        {props.alert ? (
          <ComposerBanner.Body role="alert" className="pb-1 text-muted-foreground">{props.alert}</ComposerBanner.Body>
        ) : null}
      </ComposerBanner.Root>
    </ComposerBanner.Attachment>
  );
}
