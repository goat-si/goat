import { Fragment, type ReactElement, type ReactNode } from "react";
import { ContextMenu, ContextMenuTrigger, MenuItem, MenuPopup, MenuSeparator } from "./menu";

export interface ContextAction {
  id: string;
  /** Supply the translated label from the calling feature. */
  label: string;
  icon?: ReactNode;
  disabled?: boolean;
  onSelect: () => void;
}

/** Shared context menu for application entities. Empty groups don't produce separators. */
export function ActionContextMenu({
  trigger,
  label,
  groups,
}: {
  trigger: ReactElement;
  label: string;
  groups: readonly (readonly ContextAction[])[];
}) {
  return (
    <ContextMenu>
      <ContextMenuTrigger
        render={trigger}
        onKeyDown={(event) => {
          if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
          event.preventDefault();
          const target = event.currentTarget;
          const rect = target.getBoundingClientRect();
          target.dispatchEvent(
            new MouseEvent("contextmenu", {
              bubbles: true,
              cancelable: true,
              clientX: rect.left,
              clientY: rect.bottom,
            }),
          );
        }}
      />
      <MenuPopup aria-label={label} align="start" width="content" className="min-w-40">
        {groups
          .filter(
            (group): group is readonly [ContextAction, ...ContextAction[]] => group.length > 0,
          )
          .map((group, index) => (
            <Fragment key={group[0].id}>
              {index > 0 && <MenuSeparator />}
              {group.map((action) => (
                <MenuItem key={action.id} disabled={action.disabled} onClick={action.onSelect}>
                  {action.icon && (
                    <span
                      aria-hidden="true"
                      className="grid size-4 shrink-0 place-items-center text-muted-foreground [&>svg]:size-4"
                    >
                      {action.icon}
                    </span>
                  )}
                  <span className="min-w-0 whitespace-normal break-words">{action.label}</span>
                </MenuItem>
              ))}
            </Fragment>
          ))}
      </MenuPopup>
    </ContextMenu>
  );
}
