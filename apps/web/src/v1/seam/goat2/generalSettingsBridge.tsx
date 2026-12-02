// GOAT 2 seam bridge for modular Settings › General sections under apps/web/src/settings/general/.
// Exposes the exact lifted v1 settings primitives, reactive ClientSettings accessors, diff hide-test-files
// localStorage hook, search URL template validator, and scroll/pulse helper across the @v1/surfaces boundary.
import type { KeyboardEvent, ReactNode } from "react";
import { DEFAULT_CLIENT_SETTINGS } from "@goat/contracts/settings";
import { isValidSearchUrlTemplate } from "@goat/shared/preview";
import { useHideTestFiles } from "../../components/diffs/useHideTestFiles";
import {
  SettingResetButton,
  SettingsRow,
  SettingsSection,
  scrollToSettingsTarget as v1ScrollToSettingsTarget,
} from "../../components/settings/settingsLayout";
import { Button } from "../../components/ui/button";
import { Input } from "../../components/ui/input";
import {
  Select,
  SelectItem,
  SelectPopup,
  SelectTrigger,
  SelectValue,
} from "../../components/ui/select";
import { Switch } from "../../components/ui/switch";
import { updateClientSettings, useClientSettings } from "../hooks/useSettings";
import type { GeneralClientSettings } from "./surfaces-settings.types";

export const DEFAULT_GENERAL_CLIENT_SETTINGS: GeneralClientSettings = {
  mathRenderingEnabled: DEFAULT_CLIENT_SETTINGS.mathRenderingEnabled,
  screenReaderAnnouncements: DEFAULT_CLIENT_SETTINGS.screenReaderAnnouncements,
  panelAnimationDurationMs: DEFAULT_CLIENT_SETTINGS.panelAnimationDurationMs,
  diffLayout: DEFAULT_CLIENT_SETTINGS.diffLayout,
  diffFilesCollapsed: DEFAULT_CLIENT_SETTINGS.diffFilesCollapsed,
  diffIgnoreWhitespace: DEFAULT_CLIENT_SETTINGS.diffIgnoreWhitespace,
  sidebarProjectGroupingMode: DEFAULT_CLIENT_SETTINGS.sidebarProjectGroupingMode,
  sidebarProjectSortOrder: DEFAULT_CLIENT_SETTINGS.sidebarProjectSortOrder,
  sidebarThreadSortOrder: DEFAULT_CLIENT_SETTINGS.sidebarThreadSortOrder,
  browserLinkTarget: DEFAULT_CLIENT_SETTINGS.browserLinkTarget,
  browserSearchEngine: DEFAULT_CLIENT_SETTINGS.browserSearchEngine,
  browserCustomSearchUrl: DEFAULT_CLIENT_SETTINGS.browserCustomSearchUrl,
  browserDefaultZoomFactor: DEFAULT_CLIENT_SETTINGS.browserDefaultZoomFactor,
  browserDefaultAppearance: DEFAULT_CLIENT_SETTINGS.browserDefaultAppearance,
  browserRecordingFrameRate: DEFAULT_CLIENT_SETTINGS.browserRecordingFrameRate,
  browserRecordingShowKeyPresses: DEFAULT_CLIENT_SETTINGS.browserRecordingShowKeyPresses,
  browserRecordingShowMousePresses: DEFAULT_CLIENT_SETTINGS.browserRecordingShowMousePresses,
};

export function useGeneralClientSettings(): GeneralClientSettings {
  return useClientSettings((settings) => ({
    mathRenderingEnabled: settings.mathRenderingEnabled,
    screenReaderAnnouncements: settings.screenReaderAnnouncements,
    panelAnimationDurationMs: settings.panelAnimationDurationMs,
    diffLayout: settings.diffLayout,
    diffFilesCollapsed: settings.diffFilesCollapsed,
    diffIgnoreWhitespace: settings.diffIgnoreWhitespace,
    sidebarProjectGroupingMode: settings.sidebarProjectGroupingMode,
    sidebarProjectSortOrder: settings.sidebarProjectSortOrder,
    sidebarThreadSortOrder: settings.sidebarThreadSortOrder,
    browserLinkTarget: settings.browserLinkTarget,
    browserSearchEngine: settings.browserSearchEngine,
    browserCustomSearchUrl: settings.browserCustomSearchUrl,
    browserDefaultZoomFactor: settings.browserDefaultZoomFactor,
    browserDefaultAppearance: settings.browserDefaultAppearance,
    browserRecordingFrameRate: settings.browserRecordingFrameRate,
    browserRecordingShowKeyPresses: settings.browserRecordingShowKeyPresses,
    browserRecordingShowMousePresses: settings.browserRecordingShowMousePresses,
  }));
}

export function updateGeneralClientSettings(
  patch: Partial<GeneralClientSettings>,
): Promise<boolean> {
  return updateClientSettings(patch as Parameters<typeof updateClientSettings>[0]);
}

export function useV1DiffHideTestFiles(): readonly [boolean, (next: boolean) => void] {
  const [hidden, setHidden] = useHideTestFiles();
  return [hidden, (next: boolean) => setHidden(next)] as const;
}

export function isValidBrowserSearchUrlTemplate(template: string): boolean {
  return isValidSearchUrlTemplate(template);
}

export function scrollToSettingsTarget(
  targetId: string,
  options?: { readonly highlight?: boolean },
): boolean {
  return v1ScrollToSettingsTarget(targetId, options);
}

export function V1SettingsSection({
  id,
  title,
  className,
  children,
}: {
  readonly id?: string;
  readonly title: string;
  readonly className?: string;
  readonly children: ReactNode;
}) {
  return (
    <SettingsSection id={id} title={title} className={className}>
      {children}
    </SettingsSection>
  );
}

export function V1SettingsRow({
  id,
  title,
  description,
  status,
  resetAction,
  control,
  className,
  children,
}: {
  readonly id?: string;
  readonly title: ReactNode;
  readonly description?: ReactNode;
  readonly status?: ReactNode;
  readonly resetAction?: ReactNode;
  readonly control?: ReactNode;
  readonly className?: string;
  readonly children?: ReactNode;
}) {
  return (
    <SettingsRow
      id={id}
      title={title}
      description={description}
      status={status}
      resetAction={resetAction}
      control={control}
      className={className}
    >
      {children}
    </SettingsRow>
  );
}

export function V1SettingResetButton({
  label,
  tooltip,
  disabled,
  onClick,
}: {
  readonly label: string;
  readonly tooltip?: string;
  readonly disabled?: boolean;
  readonly onClick: () => void;
}) {
  return (
    <SettingResetButton
      label={label}
      {...(tooltip !== undefined ? { tooltip } : {})}
      {...(disabled !== undefined ? { disabled } : {})}
      onClick={onClick}
    />
  );
}

export function V1SettingsSwitch({
  checked,
  disabled,
  ariaLabel,
  onCheckedChange,
}: {
  readonly checked: boolean;
  readonly disabled?: boolean;
  readonly ariaLabel: string;
  readonly onCheckedChange: (checked: boolean) => void;
}) {
  return (
    <Switch
      checked={checked}
      disabled={disabled}
      aria-label={ariaLabel}
      onCheckedChange={(next) => onCheckedChange(Boolean(next))}
    />
  );
}

export function V1SettingsSelect({
  value,
  options,
  ariaLabel,
  disabled,
  className,
  onValueChange,
}: {
  readonly value: string;
  readonly options: ReadonlyArray<{ readonly value: string; readonly label: string }>;
  readonly ariaLabel: string;
  readonly disabled?: boolean;
  readonly className?: string;
  readonly onValueChange: (value: string) => void;
}) {
  const selectedLabel = options.find((option) => option.value === value)?.label ?? value;
  return (
    <Select
      value={value}
      disabled={disabled}
      onValueChange={(next) => {
        if (next !== null) onValueChange(String(next));
      }}
    >
      <SelectTrigger
        size="sm"
        className={className ?? "w-full sm:w-44"}
        aria-label={ariaLabel}
      >
        <SelectValue>{selectedLabel}</SelectValue>
      </SelectTrigger>
      <SelectPopup align="end" alignItemWithTrigger={false}>
        {options.map((option) => (
          <SelectItem key={option.value} hideIndicator value={option.value}>
            {option.label}
          </SelectItem>
        ))}
      </SelectPopup>
    </Select>
  );
}

export function V1SettingsInput({
  value,
  placeholder,
  ariaLabel,
  disabled,
  className,
  onChange,
  onBlur,
  onKeyDown,
}: {
  readonly value: string;
  readonly placeholder?: string;
  readonly ariaLabel: string;
  readonly disabled?: boolean;
  readonly className?: string;
  readonly onChange: (value: string) => void;
  readonly onBlur?: (value: string) => void;
  readonly onKeyDown?: (event: KeyboardEvent<HTMLInputElement>) => void;
}) {
  return (
    <Input
      nativeInput
      size="sm"
      value={value}
      placeholder={placeholder}
      aria-label={ariaLabel}
      disabled={disabled}
      className={className}
      onChange={(event) => onChange(event.target.value)}
      onBlur={(event) => onBlur?.(event.target.value)}
      onKeyDown={onKeyDown}
    />
  );
}

export function V1SettingsButton({
  variant = "outline",
  size = "compact",
  disabled,
  ariaLabel,
  className,
  onClick,
  children,
}: {
  readonly variant?: "outline" | "ghost-muted";
  readonly size?: "sm" | "compact";
  readonly disabled?: boolean;
  readonly ariaLabel?: string;
  readonly className?: string;
  readonly onClick: () => void;
  readonly children: ReactNode;
}) {
  return (
    <Button
      type="button"
      variant={variant}
      size={size}
      disabled={disabled}
      aria-label={ariaLabel}
      className={className}
      onClick={onClick}
    >
      {children}
    </Button>
  );
}
