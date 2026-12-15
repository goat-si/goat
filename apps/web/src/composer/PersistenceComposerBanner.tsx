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
  readonly paused: boolean;
  readonly alert?: string | null;
  /** In display order; null leaves an action out. */
  readonly actions: ReadonlyArray<PersistenceBannerAction | null>;
}) {
  const actions = props.actions.filter((action): action is PersistenceBannerAction => action !== null);
  return (
    <ComposerBanner.Attachment data-persistence-banner="">
      <ComposerBanner.Root data-persistence-status="" placement="attached" density="comfortable" variant={props.alert ? "warning" : "default"}>
        <ComposerBanner.Row layout="inline">
          <ComposerBanner.Icon className="h-(--composer-banner-icon-column) self-start">
            <PersistenceIcon paused={props.paused} />
          </ComposerBanner.Icon>
          <ComposerBanner.Content>
            {/* Wraps instead of truncating: a narrow composer or a long translation keeps both the mode and its state
                readable, and the state moves to the next line as one piece. */}
            <span role="status" className="min-w-0 font-medium leading-7 wrap-anywhere sm:leading-6">
              {props.label}
              <span aria-hidden> · </span>
              <span className="inline-block max-w-full">{props.state}</span>
            </span>
          </ComposerBanner.Content>
          {actions.length > 0 ? (
            <ComposerBanner.Actions>
              {actions.map((action) => (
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
