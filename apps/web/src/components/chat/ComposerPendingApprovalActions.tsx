import { msg, useGT, useMessages } from "gt-react";
import {
  type ProviderApprovalDecision,
  type ProviderApprovalOption,
  type RuntimeRequestId,
} from "@goat/contracts";
import { memo } from "react";
import { EllipsisIcon, TriangleAlertIcon } from "~/components/solar";
import { Button } from "../ui/button";
import { Menu, MenuItem, MenuPopup, MenuTrigger } from "../ui/menu";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { composerFloatingLayerProps } from "./composerEventScope";

interface ComposerPendingApprovalActionsProps {
  requestId: RuntimeRequestId;
  isResponding: boolean;
  canRespond: boolean;
  disabled?: boolean;
  options?: ReadonlyArray<ProviderApprovalOption> | undefined;
  onRespondToApproval: (
    requestId: RuntimeRequestId,
    decision: ProviderApprovalDecision,
  ) => Promise<unknown>;
}

const DEFAULT_APPROVAL_OPTIONS = [
  { decision: "cancel", label: msg("Cancel") },
  { decision: "decline", label: msg("Decline") },
  { decision: "acceptForSession", label: msg("Always allow this session") },
  { decision: "accept", label: msg("Approve") },
] satisfies ReadonlyArray<ProviderApprovalOption>;

function approvalLabel(option: ProviderApprovalOption, gt: ReturnType<typeof useGT>) {
  switch (option.label) {
    case "Approve":
      return gt("Approve");
    case "Decline":
      return gt("Decline");
    case "Cancel":
      return gt("Cancel");
    case "Allow once":
      return gt("Allow once");
    case "Deny":
      return gt("Deny");
    case "Always allow":
      return gt("Always allow");
    case "Allow for this session":
    case "Always allow this session":
      return gt("Always allow this session");
    case "Allow for this thread":
      return gt("Allow for this thread");
    case "Allow all edits this session":
      return gt("Allow all edits this session");
  }
  if (option.decision === "acceptForSession") {
    const action = /^Allow every (.+) request this session$/su.exec(option.label);
    if (action?.[1]) return gt("Allow every {action} request this session", { action: action[1] });
    const scope = /^Allow (.+) this session$/su.exec(option.label);
    if (scope?.[1]) return gt("Allow {scope} this session", { scope: scope[1] });
  }
  return option.label;
}

export const ComposerPendingApprovalActions = memo(function ComposerPendingApprovalActions({
  requestId,
  isResponding,
  canRespond,
  disabled = false,
  options = DEFAULT_APPROVAL_OPTIONS,
  onRespondToApproval,
}: ComposerPendingApprovalActionsProps) {
  const gt = useGT();
  const m = useMessages();
  function optionLabel(option: ProviderApprovalOption) {
    const standard = DEFAULT_APPROVAL_OPTIONS.find(
      (entry) => entry.decision === option.decision && entry.label === option.label,
    );
    return standard ? m(standard.label) : approvalLabel(option, gt);
  }
  const primaryOptions = options.filter(
    (option) => option.decision === "decline" || option.decision === "accept",
  );
  const moreOptions = options.filter(
    (option) => option.decision !== "decline" && option.decision !== "accept",
  );

  return (
    <>
      {primaryOptions.map((option) => {
        const button = (
          <Button
            key={option.decision}
            size="xs"
            variant={option.decision === "accept" ? "default" : "outline"}
            disabled={disabled || isResponding || !canRespond}
            aria-description={option.warning}
            onClick={() => {
              if (!disabled && !isResponding) {
                void onRespondToApproval(requestId, option.decision);
              }
            }}
          >
            {option.warning ? <TriangleAlertIcon className="size-3 shrink-0" /> : null}
            <span className="max-w-40 truncate">{optionLabel(option)}</span>
          </Button>
        );
        return option.warning ? (
          <Tooltip key={option.decision}>
            <TooltipTrigger render={button} />
            <TooltipPopup side="top">{option.warning}</TooltipPopup>
          </Tooltip>
        ) : (
          button
        );
      })}
      {moreOptions.length > 0 ? (
        <Menu>
          <MenuTrigger
            disabled={disabled || isResponding}
            render={
              <Button size="icon-xs" variant="outline" aria-label={gt("More approval options")} />
            }
          >
            <EllipsisIcon />
          </MenuTrigger>
          <MenuPopup {...composerFloatingLayerProps} side="top" align="end" width="content">
            {moreOptions.map((option) => {
              const item = (
                <MenuItem
                  key={option.decision}
                  disabled={disabled || isResponding}
                  aria-description={option.warning}
                  onClick={() => {
                    if (!disabled && !isResponding)
                      void onRespondToApproval(requestId, option.decision);
                  }}
                >
                  {option.warning ? <TriangleAlertIcon className="size-3 text-warning" /> : null}
                  <span className="min-w-0 whitespace-normal wrap-break-word">
                    {optionLabel(option)}
                  </span>
                </MenuItem>
              );
              return option.warning ? (
                <Tooltip key={option.decision}>
                  <TooltipTrigger render={item} />
                  <TooltipPopup side="top">{option.warning}</TooltipPopup>
                </Tooltip>
              ) : (
                item
              );
            })}
          </MenuPopup>
        </Menu>
      ) : null}
    </>
  );
});
