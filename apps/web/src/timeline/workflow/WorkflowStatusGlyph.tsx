import {
  CircleCheckIcon,
  CircleDashedIcon,
  CircleDotIcon,
  CircleIcon,
  CircleSlashIcon,
  CircleStopIcon,
  CircleXIcon,
  ClockIcon,
  LoaderCircleIcon,
  type IconComponent,
} from "~/components/solar";
import { observeVisibleAnimation } from "~/lib/visibleAnimation";
import type { WorkflowMark } from "./workflowPresentation.ts";

const GLYPHS: Readonly<Record<WorkflowMark, IconComponent>> = {
  queued: CircleDashedIcon,
  running: CircleDotIcon,
  waiting: ClockIcon,
  completed: CircleCheckIcon,
  failed: CircleXIcon,
  interrupted: CircleSlashIcon,
  stopped: CircleStopIcon,
  unknown: CircleIcon,
};

/** The mark of a state. A word always stands beside it. `moving` turns it while the run works, one per card. */
export function WorkflowStatusGlyph({ mark, moving = false }: { readonly mark: WorkflowMark; readonly moving?: boolean }) {
  const Icon = moving ? LoaderCircleIcon : GLYPHS[mark];
  return (
    <span
      aria-hidden="true"
      className="workflow-glyph"
      data-mark={mark}
      ref={moving ? observeVisibleAnimation : undefined}
      {...(moving ? { "data-moving": "" } : {})}
    >
      <Icon />
    </span>
  );
}
