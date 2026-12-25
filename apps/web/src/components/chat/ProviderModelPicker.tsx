import {
  ANTIGRAVITY_DEFAULT_MODEL,
  AuthProvidersManageScope,
  type ProviderInstanceId,
  type EnvironmentId,
  type ProviderDriverKind,
  type ResolvedKeybindingsConfig,
} from "@goat2/contracts";
import { RegistryContext } from "@effect/atom-react";
import {
  lazy,
  memo,
  Suspense,
  useContext,
  useEffect,
  useEffectEvent,
  useRef,
  useState,
} from "react";
import { Badge } from "../ui/badge";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { useMediaQuery } from "../../hooks/useMediaQuery";
import { cn } from "~/lib/utils";
import {
  retainedModelWhileProviderLocked,
  resolveModelPickerSelectedModel,
} from "./ProviderModelPicker.logic";
import { ChatGptSharingControl } from "./ChatGptSharingControl";
import { ProviderInstanceIcon } from "./ProviderInstanceIcon";
import { type ModelEsque, getDisplayModelName, getTriggerDisplayModelName } from "./providerIconUtils";
import { shouldShowInstanceBadge, type ProviderInstanceEntry } from "../../providerInstances";
import {
  ComposerControl,
  ComposerControlChevron,
  type ComposerControlSize,
} from "./ComposerControl";
import { useComposerMenuProps } from "./composerEventScope";
import { shortcutLabelForCommand } from "../../keybindings";
import { useEnvironment } from "../../state/environments";
import { useEnvironmentScope } from "../../state/session";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import "../../i18n/groups/composerView.ts";
import { useWebT } from "../../i18n/index.ts";

// The picker body loads on first open (or trigger hover/focus), keeping its virtualized list out of first-frame JS.
const loadModelPickerContent = () => import("./ModelPickerContent");
const LazyModelPickerContent = lazy(() =>
  loadModelPickerContent().then((module) => ({
    default: module.ModelPickerContent,
  })),
);

// The wizard only loads once someone presses "Add provider" in the rail.
const AddProviderInstanceDialog = lazy(() =>
  import("../settings/AddProviderInstanceDialog").then((module) => ({
    default: module.AddProviderInstanceDialog,
  })),
);

/** Holds the page still behind the open picker; its lifetime is the popup element's. */
function lockBackgroundScroll(popup: HTMLElement | null) {
  if (!popup) return;
  const { documentElement, body } = document;
  const previousDocumentOverscrollBehavior = documentElement.style.overscrollBehavior;
  const previousBodyOverflow = body.style.overflow;
  const previousBodyPaddingRight = body.style.paddingRight;
  const scrollbarWidth = window.innerWidth - documentElement.clientWidth;

  documentElement.style.overscrollBehavior = "contain";
  body.style.overflow = "hidden";
  if (scrollbarWidth > 0) {
    body.style.paddingRight = `${scrollbarWidth}px`;
  }

  const shouldAllowOverlayScroll = (target: EventTarget | null) => {
    return target instanceof Element && target.closest("[data-model-picker-content]");
  };
  const preventBackgroundWheel = (event: WheelEvent) => {
    if (shouldAllowOverlayScroll(event.target)) {
      return;
    }
    event.preventDefault();
  };
  const preventBackgroundTouchMove = (event: TouchEvent) => {
    if (shouldAllowOverlayScroll(event.target)) {
      return;
    }
    event.preventDefault();
  };

  document.addEventListener("wheel", preventBackgroundWheel, { capture: true, passive: false });
  document.addEventListener("touchmove", preventBackgroundTouchMove, {
    capture: true,
    passive: false,
  });

  return () => {
    document.removeEventListener("wheel", preventBackgroundWheel, { capture: true });
    document.removeEventListener("touchmove", preventBackgroundTouchMove, { capture: true });
    documentElement.style.overscrollBehavior = previousDocumentOverscrollBehavior;
    body.style.overflow = previousBodyOverflow;
    body.style.paddingRight = previousBodyPaddingRight;
  };
}

export const ProviderModelPicker = memo(function ProviderModelPicker(props: {
  environmentId: EnvironmentId | null;
  workspaceCwd?: string | null;
  activeInstanceId: ProviderInstanceId;
  model: string;
  preserveSelectedModel?: boolean;
  selectedModels?: ReadonlyArray<{ instanceId: ProviderInstanceId; model: string }>;
  onToggleModel?: (instanceId: ProviderInstanceId, model: string) => void;
  lockedProvider: ProviderDriverKind | null;
  lockedContinuationGroupKey?: string | null;
  instanceEntries: ReadonlyArray<ProviderInstanceEntry>;
  keybindings?: ResolvedKeybindingsConfig;
  modelOptionsByInstance: ReadonlyMap<ProviderInstanceId, ReadonlyArray<ModelEsque>>;
  activeProviderIconClassName?: string;
  instanceIndicatorBackground?: string;
  size?: ComposerControlSize;
  compact?: boolean;
  isComposerOwned?: boolean;
  disabled?: boolean;
  terminalOpen?: boolean;
  open?: boolean;
  triggerClassName?: string;
  /** Which trigger edge the picker popup lines up with. */
  popupAlign?: "start" | "end";
  triggerLabel?: string;
  triggerAriaLabel?: string;
  onOpenChange?: (open: boolean) => void;
  onOpenProviderSetup?: (instanceId: ProviderInstanceId) => void;
  getModelDisabledReason?: (instanceId: ProviderInstanceId, model: string) => string | null;
  onInstanceModelChange: (instanceId: ProviderInstanceId, model: string) => void;
}) {
  const t = useWebT();
  const composerFloatingLayerProps = useComposerMenuProps();
  const [uncontrolledIsMenuOpen, setUncontrolledIsMenuOpen] = useState(false);
  const isMenuOpen = props.open ?? uncontrolledIsMenuOpen;
  const registry = useContext(RegistryContext);
  const refreshProviders = useAtomCommand(serverEnvironment.refreshProviders, {
    reportFailure: false,
  });
  const refreshCatalog = useEffectEvent(() => {
    const environmentId = props.environmentId;
    if (
      environmentId === null ||
      registry.get(serverEnvironment.configValueAtom(environmentId))?.environment.capabilities
        .modelCatalogRefresh !== true
    )
      return;
    void refreshProviders({ environmentId, input: { modelCatalogOnly: true } });
  });
  // oxlint-disable-next-line goat/react-effect-budget -- controlled and keyboard openings also refresh the catalog
  useEffect(() => {
    if (isMenuOpen) refreshCatalog();
  }, [isMenuOpen]);
  const searchInputRef = useRef<HTMLInputElement>(null);
  const popupRef = useRef<HTMLDivElement>(null);
  const isCoarsePointer = useMediaQuery({ pointer: "coarse" });
  const bindPopup = (popup: HTMLDivElement | null) => {
    popupRef.current = popup;
    const unlock = lockBackgroundScroll(popup);
    return () => {
      popupRef.current = null;
      unlock?.();
    };
  };
  const size = props.size ?? "sm";
  // Only the composer's picker offers "Add provider"; settings pickers already sit next to provider settings.
  const addProviderEnvironmentId = props.isComposerOwned ? props.environmentId : null;
  const canManageProviders = useEnvironmentScope(
    addProviderEnvironmentId,
    AuthProvidersManageScope,
  );
  const namedEnvironment = useEnvironment(addProviderEnvironmentId)?.label;
  const environmentLabel = namedEnvironment ?? t("composerView.thisEnvironment");
  const [isAddProviderOpen, setIsAddProviderOpen] = useState(false);
  const [addedInstanceId, setAddedInstanceId] = useState<ProviderInstanceId | null>(null);

  const activeEntry =
    props.instanceEntries.find((entry) => entry.instanceId === props.activeInstanceId) ?? null;

  const activeInstanceId = props.activeInstanceId;
  const selectedInstanceOptions = props.modelOptionsByInstance.get(activeInstanceId) ?? [];
  const selectedModel: ModelEsque | undefined =
    resolveModelPickerSelectedModel({
      driverKind: activeEntry?.driverKind,
      model: props.model,
      options: selectedInstanceOptions,
    }) ??
    retainedModelWhileProviderLocked(activeEntry, props.model) ??
    (props.preserveSelectedModel
      ? activeEntry?.models.find((candidate) => candidate.slug === props.model)
      : activeEntry?.driverKind === "opencode" || activeEntry?.driverKind === "antigravity"
        ? undefined
        : selectedInstanceOptions[0]);
  const withAvailability = (name: string, model: ModelEsque) =>
    model.isUnavailable ? t("composerView.modelUnavailable", { model: name }) : name;
  const triggerTitle = selectedModel
    ? getTriggerDisplayModelName(selectedModel, activeEntry?.driverKind)
    : props.model === ANTIGRAVITY_DEFAULT_MODEL
      ? t("mediaGen.studio.chooseModel")
      : props.model || t("mediaGen.studio.chooseModel");
  const triggerLabel = selectedModel
    ? withAvailability(getDisplayModelName(selectedModel), selectedModel)
    : triggerTitle;
  const showInstanceBadge =
    activeEntry !== null && shouldShowInstanceBadge(activeEntry, props.instanceEntries);

  const setIsMenuOpen = (open: boolean) => {
    if (!open) setAddedInstanceId(null);
    props.onOpenChange?.(open);
    if (props.open === undefined) {
      setUncontrolledIsMenuOpen(open);
    }
  };

  // The picker closes while the dialog is open so its window shortcuts and outside-press
  // handling stay out of the wizard, then reopens on whatever the person added.
  const openAddProvider = () => {
    setIsMenuOpen(false);
    setIsAddProviderOpen(true);
  };
  const closeAddProvider = () => {
    setIsAddProviderOpen(false);
    if (!props.disabled) setIsMenuOpen(true);
  };

  const handleInstanceModelChange = (instanceId: ProviderInstanceId, model: string) => {
    if (props.disabled) return;
    props.onInstanceModelChange(instanceId, model);
    setIsMenuOpen(false);
  };

  const shortcutLabel = props.keybindings
    ? shortcutLabelForCommand(props.keybindings, "modelPicker.toggle")
    : null;
  const selectedEntries = props.selectedModels?.map((selection) => {
    const entry = props.instanceEntries.find(
      (candidate) => candidate.instanceId === selection.instanceId,
    );
    const model = resolveModelPickerSelectedModel({
      driverKind: entry?.driverKind,
      model: selection.model,
      options: props.modelOptionsByInstance.get(selection.instanceId) ?? [],
    });
    return {
      ...selection,
      entry,
      label: model
        ? withAvailability(getTriggerDisplayModelName(model, entry?.driverKind), model)
        : selection.model,
      fullLabel: model
        ? withAvailability(getDisplayModelName(model), model)
        : selection.model,
    };
  });
  const firstModelNames = selectedEntries
    ?.slice(0, 2)
    .map((selection) => selection.label)
    .join(", ");
  const multipleLabel = selectedEntries
    ? selectedEntries.length === 0
      ? t("composerView.chooseModels")
      : selectedEntries.length > 2
        ? t("composerView.moreModels", { models: firstModelNames ?? "", count: selectedEntries.length - 2 })
        : firstModelNames
    : undefined;
  const allModelNames = selectedEntries
    ? selectedEntries.map((selection) => selection.fullLabel).join(", ") || t("composerView.chooseModels")
    : undefined;
  const triggerTooltipContent = shortcutLabel
    ? `${props.triggerLabel ?? allModelNames ?? triggerLabel} · ${shortcutLabel}`
    : (props.triggerLabel ?? allModelNames ?? triggerLabel);

  return (
    <Popover
      open={isMenuOpen}
      onOpenChange={(open) => {
        if (props.disabled) {
          setIsMenuOpen(false);
          return;
        }
        setIsMenuOpen(open);
      }}
    >
      <PopoverTrigger
        render={
          <ComposerControl
            aria-label={
              props.triggerAriaLabel ?? props.triggerLabel ?? allModelNames ?? triggerLabel
            }
            size={size}
            data-chat-provider-model-picker="true"
            className={cn(
              "min-w-0 shrink justify-between whitespace-nowrap",
              props.compact
                ? "max-w-42 shrink-0"
                : !props.isComposerOwned && "max-w-48 sm:max-w-56",
              props.triggerClassName,
            )}
            disabled={props.disabled}
            onPointerEnter={() => {
              void loadModelPickerContent();
            }}
            onFocus={() => {
              void loadModelPickerContent();
            }}
          />
        }
      >
        <span
          className={cn("flex min-w-0 flex-1 items-center", size === "xs" ? "gap-1" : "gap-1.5")}
        >
          {selectedEntries && props.triggerLabel === undefined ? (
            <span className="flex shrink-0 items-center -space-x-1" aria-hidden="true">
              {selectedEntries
                .slice(0, 3)
                .map((selection) =>
                  selection.entry ? (
                    <ProviderInstanceIcon
                      key={`${selection.instanceId}:${selection.model}`}
                      driverKind={selection.entry.driverKind}
                      displayName={selection.entry.displayName}
                      accentColor={selection.entry.accentColor}
                      className="size-4 rounded-full bg-(--chat-composer-glass-surface,var(--background)) ring-2 ring-(--chat-composer-glass-surface,var(--background))"
                      iconClassName="size-4"
                    />
                  ) : null,
                )}
              {selectedEntries.length > 3 ? (
                <span className="relative z-30 flex size-4 items-center justify-center rounded-full bg-(--chat-composer-glass-surface,var(--background)) text-3xs ring-2 ring-(--chat-composer-glass-surface,var(--background))">
                  +{selectedEntries.length - 3}
                </span>
              ) : null}
            </span>
          ) : activeEntry && props.triggerLabel === undefined ? (
            <ProviderInstanceIcon
              driverKind={activeEntry.driverKind}
              displayName={activeEntry.displayName}
              accentColor={activeEntry.accentColor}
              acpRegistryAgentId={activeEntry.acpRegistryAgentId}
              acpRegistryIconUrl={activeEntry.acpRegistryIconUrl}
              showBadge={showInstanceBadge}
              className="size-4"
              iconClassName={cn("size-4", props.activeProviderIconClassName)}
              indicatorBackground={props.instanceIndicatorBackground ?? "var(--contrast-input)"}
              badgeClassName={cn(
                "right-[-0.125rem] bottom-[-0.125rem] h-3 min-w-3 px-0.5 text-5xs",
                size === "xs" && "shadow-none",
              )}
            />
          ) : null}
          <Tooltip>
            <TooltipTrigger
              render={
                <span
                  className="min-w-0 flex-1 overflow-hidden truncate"
                  data-chat-provider-model-picker-label="true"
                />
              }
            >
              {props.triggerLabel ?? multipleLabel ?? triggerTitle}
            </TooltipTrigger>
            <TooltipPopup side="top">{triggerTooltipContent}</TooltipPopup>
          </Tooltip>
          {selectedModel?.isUnavailable && !selectedEntries && props.triggerLabel === undefined ? (
            <Badge variant="outline" size="sm">
              {t("providers.state.unavailable")}
            </Badge>
          ) : null}
        </span>
        {props.isComposerOwned ? null : (
          <span aria-hidden="true" className="flex items-center">
            <ComposerControlChevron size={size} />
          </span>
        )}
      </PopoverTrigger>
      <PopoverPopup
        {...(props.isComposerOwned ? composerFloatingLayerProps : {})}
        ref={bindPopup}
        initialFocus={isCoarsePointer ? popupRef : searchInputRef}
        align={props.popupAlign ?? "start"}
        className="before:hidden"
        padding="none"
        touchBackdrop
      >
        <Suspense fallback={null}>
          {isMenuOpen ? (
            <LazyModelPickerContent
              searchInputRef={searchInputRef}
              environmentId={props.environmentId}
              workspaceCwd={props.workspaceCwd ?? null}
              activeInstanceId={activeInstanceId}
              model={props.model}
              {...(props.selectedModels !== undefined ? { selectedModels: props.selectedModels } : {})}
              {...(props.onToggleModel
                ? {
                    onToggleModel: (instanceId: ProviderInstanceId, model: string) => {
                      if (!props.disabled) props.onToggleModel?.(instanceId, model);
                    },
                  }
                : {})}
              lockedProvider={props.lockedProvider}
              lockedContinuationGroupKey={props.lockedContinuationGroupKey ?? null}
              instanceEntries={props.instanceEntries}
              {...(props.keybindings ? { keybindings: props.keybindings } : {})}
              modelOptionsByInstance={props.modelOptionsByInstance}
              terminalOpen={props.terminalOpen ?? false}
              onRequestClose={() => setIsMenuOpen(false)}
              {...(addProviderEnvironmentId
                ? {
                    onAddProvider: openAddProvider,
                    addProviderDisabledReason: canManageProviders
                      ? null
                      : namedEnvironment === undefined
                        ? t("composerView.manageProvidersDeniedHere")
                        : t("composerView.manageProvidersDenied", { environment: namedEnvironment }),
                    initialSelectedInstanceId: addedInstanceId,
                  }
                : {})}
              {...(props.onOpenProviderSetup ? { onOpenProviderSetup: props.onOpenProviderSetup } : {})}
              getModelDisabledReason={(instanceId, model) =>
                props.disabled
                  ? t("composerView.pickerDisabled")
                  : (props.getModelDisabledReason?.(instanceId, model) ?? null)
              }
              onInstanceModelChange={handleInstanceModelChange}
            />
          ) : null}
        </Suspense>
        {props.selectedModels === undefined ? (
          <ChatGptSharingControl provider={activeEntry?.snapshot ?? null} />
        ) : null}
      </PopoverPopup>
      {addProviderEnvironmentId && isAddProviderOpen && canManageProviders ? (
        <Suspense fallback={null}>
          <AddProviderInstanceDialog
            open
            environmentId={addProviderEnvironmentId}
            environmentLabel={environmentLabel}
            onOpenChange={(open) => {
              if (!open) closeAddProvider();
            }}
            onFinished={({ instanceId }) => setAddedInstanceId(instanceId)}
          />
        </Suspense>
      ) : null}
    </Popover>
  );
});
