import { useWebT } from "../i18n/index";
import { LAUNCHER_SHORTCUT_BLOCKING_LAYERS } from "./useRightPanelNewShortcut";
import {
  SmartphoneIcon as Smartphone,
  ChevronDownIcon as ChevronDown,
  FileDiffIcon as FileDiff,
  FilesIcon as Files,
  GlobeIcon as Globe2,
  TerminalIcon as TerminalSquare,
} from "~/components/solar";
import {
  type KeyboardEvent as ReactKeyboardEvent,
  useEffect,
  useEffectEvent,
  useState,
} from "react";
import { cn } from "~/lib/utils";
import { Button } from "~/components/ui/button";
import { Kbd } from "~/components/ui/kbd";
import { Menu, MenuItem, MenuPopup, MenuTrigger } from "~/components/ui/menu";
import { isImeComposingEvent } from "~/ui-state/ime";
import { DisabledReasonTooltip } from "./RightPanelSurfaceMenuItem";
import { PullRequestGlyph } from "~/components/pullRequest/pullRequestIcons";
import { BoardGlyph } from "~/board/BoardGlyph";
import "~/i18n/groups/boardTab.ts";
import {
  surfaceOffered,
  type RightPanelLauncherSurface,
} from "./rightPanelSurfaceAvailability";
import {
  surfaceShortcutActionForKey,
  surfaceShortcutTargetsTypingContext,
} from "./rightPanelSurfaceMenu";

export function RightPanelEmptyState(props: {
  onAddBrowser: () => void;
  onAddBrowserInProfile: (profileId: string) => void;
  browserProfiles: ReadonlyArray<{ readonly id: string; readonly name: string }>;
  onAddTerminal: () => void;
  onAddDiff: () => void;
  onAddFiles: () => void;
  onAddPullRequest: () => void;
  onAddPullRequests: () => void;
  onAddDevice: () => void;
  onAddBoard?: (() => void) | undefined;
  boardAvailable?: boolean | undefined;
  browserAvailable: boolean;
  terminalAvailable: boolean;
  diffAvailable: boolean;
  filesAvailable: boolean;
  pullRequestAvailable: boolean;
  pullRequestsAvailable: boolean;
  deviceAvailable: boolean;
  offeredSurfaces: ReadonlySet<RightPanelLauncherSurface> | undefined;
}) {
  const t = useWebT();
  const [highlight, setHighlight] = useState(-1);

  const allActions = [
    {
      label: t("settings.skillsMcp.builtin.browser.label"),
      kind: "browser",
      icon: Globe2,
      shortcut: "B",
      available: props.browserAvailable,
      disabledReason: t("rightPanel.onlyDesktop"),
      onClick: props.onAddBrowser,
    },
    {
      label: t("settings.projects.symbol.terminal"),
      kind: "terminal",
      icon: TerminalSquare,
      shortcut: "T",
      available: props.terminalAvailable,
      disabledReason: t("rightPanel.whenProject"),
      onClick: props.onAddTerminal,
    },
    {
      label: t("botSidebar.libraryFiles"),
      kind: "files",
      icon: Files,
      shortcut: "F",
      available: props.filesAvailable,
      disabledReason: t("rightPanel.whenProject"),
      onClick: props.onAddFiles,
    },
    {
      label: t("settings.general.jump.diff"),
      kind: "diff",
      icon: FileDiff,
      shortcut: "D",
      available: props.diffAvailable,
      disabledReason: t("rightPanel.gitRepos"),
      onClick: props.onAddDiff,
    },
    {
      label: t("rightPanel.pullRequest"),
      kind: "pullRequest",
      icon: PullRequestGlyph.pullRequest,
      shortcut: "P",
      available: props.pullRequestAvailable,
      disabledReason: t("rightPanel.noBranchPr"),
      onClick: props.onAddPullRequest,
    },
    {
      label: t("threadPr.switcherAria"),
      kind: "pullRequests",
      icon: PullRequestGlyph.link,
      shortcut: "L",
      available: props.pullRequestsAvailable,
      disabledReason: t("rightPanel.noLinkedPr"),
      onClick: props.onAddPullRequests,
    },
    {
      label: t("settings.memory.sync.columnDevice"),
      kind: "device",
      description: t("rightPanel.watchDevice"),
      icon: Smartphone,
      shortcut: "M",
      available: props.deviceAvailable,
      disabledReason: t("rightPanel.fromThread"),
      onClick: props.onAddDevice,
    },
    {
      label: t("boardTab.title"),
      kind: "board",
      icon: BoardGlyph,
      shortcut: "O",
      available: props.boardAvailable === true,
      disabledReason: t("rightPanel.fromThread"),
      onClick: () => props.onAddBoard?.(),
    },
  ] as const;
  const actions = allActions.filter((action) => surfaceOffered(props.offeredSurfaces, action.kind));

  type SurfaceAction = (typeof allActions)[number];

  const availableActions = actions.filter((action) => action.available);
  const highlightIndex =
    availableActions.length === 0 ? -1 : Math.min(highlight, availableActions.length - 1);

  const handleShortcut = useEffectEvent((event: KeyboardEvent) => {
    const action = surfaceShortcutActionForKey(availableActions, event);
    if (!action) return;
    if (document.querySelector(LAUNCHER_SHORTCUT_BLOCKING_LAYERS)) return;
    const target = event.composedPath()[0] ?? event.target;
    if (target instanceof Element && surfaceShortcutTargetsTypingContext(target)) return;
    event.preventDefault();
    event.stopPropagation();
    action.onClick();
  });
  useEffect(() => {
    const handler = (event: KeyboardEvent) => handleShortcut(event);
    window.addEventListener("keydown", handler, true);
    return () => window.removeEventListener("keydown", handler, true);
  }, []);

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.defaultPrevented || isImeComposingEvent(event) || event.metaKey || event.ctrlKey || event.altKey) return;
    if (availableActions.length === 0) return;
    if (event.key === "ArrowDown" || event.key === "ArrowRight") {
      event.preventDefault();
      setHighlight((highlightIndex + 1) % availableActions.length);
      return;
    }
    if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
      event.preventDefault();
      setHighlight(
        highlightIndex === -1
          ? availableActions.length - 1
          : (highlightIndex - 1 + availableActions.length) % availableActions.length,
      );
      return;
    }
    if (event.key === "Enter") {
      if (event.target !== event.currentTarget) return;
      const action = availableActions[highlightIndex];
      if (!action) return;
      event.preventDefault();
      action.onClick();
    }
  };

  const isHighlighted = (action: SurfaceAction) =>
    highlightIndex !== -1 && availableActions[highlightIndex] === action;

  const actionIcon = (action: SurfaceAction, iconClassName = "size-4") => {
    const Icon = action.icon;
    return (
      <span className="relative inline-flex shrink-0">
        <Icon className={iconClassName} />
      </span>
    );
  };

  return (
    <div
      data-workspace-focus-default
      tabIndex={0}
      onKeyDown={handleKeyDown}
      aria-label={t("rightPanel.openSurface")}
      data-surface-launcher-keys={availableActions.map((action) => action.shortcut).join("")}
      className={cn(
        "scrollbar-gutter-both flex min-h-0 flex-1 items-center justify-center overflow-y-auto px-6 outline-none",
        "pb-(--workspace-topbar-height)",
      )}
    >
      <div className="w-full max-w-xs py-6">
        <h3 className="mb-3 text-center font-medium text-foreground text-sm">{t("rightPanel.openSurface")}</h3>
        <div className="flex flex-col gap-0.5">
          {actions.map((action) =>
            action.available ? (
              <div
                key={action.label}
                className="group relative"
                onMouseEnter={() => setHighlight(availableActions.indexOf(action))}
                onMouseLeave={() =>
                  setHighlight((current) =>
                    current === availableActions.indexOf(action) ? -1 : current,
                  )
                }
              >
                <button
                  type="button"
                  onClick={action.onClick}
                  className={cn(
                    "flex h-8 w-full cursor-pointer items-center gap-2.5 rounded-(--control-radius) px-2.5 text-left text-sm transition-colors group-hover:bg-accent/60",
                    isHighlighted(action) && "bg-accent/60",
                  )}
                >
                  {actionIcon(action, "size-4")}
                  <span
                    className={cn(
                      "min-w-0 flex-1 truncate",
                      action.kind === "browser" && props.browserProfiles.length > 1 && "pr-7",
                    )}
                  >
                    {action.label}
                  </span>
                  <Kbd>{action.shortcut}</Kbd>
                </button>
                {action.kind === "browser" && props.browserProfiles.length > 1 ? (
                  <Menu>
                    <MenuTrigger
                      render={
                        <Button
                          aria-label={t("rightPanel.browserProfile")}
                          className="absolute top-1/2 right-8 -translate-y-1/2"
                          size="icon-xs"
                          variant="ghost-muted"
                        />
                      }
                    >
                      <ChevronDown className="size-3.5" />
                    </MenuTrigger>
                    <MenuPopup align="end" side="bottom" sideOffset={6} className="max-w-56">
                      {props.browserProfiles.map((profile) => (
                        <MenuItem
                          key={profile.id}
                          onClick={() => props.onAddBrowserInProfile(profile.id)}
                        >
                          <span className="min-w-0 truncate">{profile.name}</span>
                        </MenuItem>
                      ))}
                    </MenuPopup>
                  </Menu>
                ) : null}
              </div>
            ) : (
              <DisabledReasonTooltip
                key={action.label}
                reason={action.disabledReason}
                trigger={
                  <div
                    tabIndex={0}
                    aria-disabled="true"
                    className="flex h-8 w-full cursor-default items-center gap-2.5 rounded-(--control-radius) px-2.5 text-left text-sm opacity-50"
                  >
                    {actionIcon(action, "size-4")}
                    <span className="min-w-0 flex-1 truncate">{action.label}</span>
                    <Kbd>{action.shortcut}</Kbd>
                  </div>
                }
              />
            ),
          )}
        </div>
      </div>
    </div>
  );
}
