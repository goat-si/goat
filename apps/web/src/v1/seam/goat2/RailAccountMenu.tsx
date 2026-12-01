// GOAT 2 seam (lane F, owner 2026-11-30; compact redesign 2026-12-01): the rail's bottom-left account & quick-actions
// avatar popover (ChatGPT macOS + Synara AccountFooterControl pattern). Keeps the popover compact (identity header,
// Settings with shortcut hint, Keyboard shortcuts, live 3-way Theme picker synced with Settings › Appearance via
// useTheme(), and a clickable build row opening Settings › About); the full 14-item Settings sidebar lives inside
// Settings mode.
import {
  InfoIcon,
  KeyboardIcon,
  MonitorIcon,
  MoonIcon,
  SettingsIcon,
  SunIcon,
  UserRoundIcon,
  type IconComponent,
} from "../../components/solar/index.tsx";
import {
  Menu,
  MenuGroup,
  MenuGroupLabel,
  MenuItem,
  MenuPopup,
  MenuRadioGroup,
  MenuRadioItem,
  MenuSeparator,
  MenuShortcut,
  MenuTrigger,
} from "../../components/ui/menu";
import { isMacPlatform } from "../../lib/utils";
import { useTheme, type ThemeMode } from "../hooks/useTheme";
import { V1Boundary } from "../V1Boundary";

const DEFAULT_SETTINGS_PATH = "/settings/general";
const KEYBINDINGS_SETTINGS_PATH = "/settings/keybindings";
const ABOUT_SETTINGS_PATH = "/settings/about";

const DEFAULT_IDENTITY_NAME = "Local mode";
const DEFAULT_IDENTITY_SUBTITLE = "Settings & preferences";

export interface RailAccountIdentity {
  readonly name: string;
  readonly subtitle?: string | undefined;
}

export interface RailAccountMenuProps {
  /** Settings is open (the avatar shows as the current place, as the gear did). */
  readonly active: boolean;
  /** The build line at the end of the menu ("<commit> · <branch>", or "Demo"); clickable to open About; none when unknown. */
  readonly build: string | null;
  /** Path opened by the primary Settings action (defaults to "/settings/general"). */
  readonly settingsPath?: string | undefined;
  /** Optional local/owner identity shown in the top header; falls back honestly to "Local mode". */
  readonly identity?: RailAccountIdentity | null | undefined;
  /** Platform string override (defaults to navigator.platform) for shortcut hints (⌘, vs Ctrl+,). */
  readonly platform?: string | undefined;
  readonly onOpen: (path: string) => void;
}

const THEME_OPTIONS: ReadonlyArray<{
  readonly value: ThemeMode;
  readonly label: string;
  readonly icon: IconComponent;
}> = [
  { value: "system", label: "System", icon: MonitorIcon },
  { value: "light", label: "Light", icon: SunIcon },
  { value: "dark", label: "Dark", icon: MoonIcon },
];

function isThemeMode(value: unknown): value is ThemeMode {
  return value === "system" || value === "light" || value === "dark";
}

function isEffectiveMacPlatform(platform?: string): boolean {
  const effectivePlatform =
    platform ?? (typeof navigator !== "undefined" ? navigator.platform : "");
  return isMacPlatform(effectivePlatform);
}

export function RailAccountMenu({
  active,
  build,
  settingsPath,
  identity,
  platform,
  onOpen,
}: RailAccountMenuProps) {
  const { theme, resolvedTheme, setTheme } = useTheme();
  const primarySettingsPath =
    settingsPath && settingsPath.trim().length > 0 ? settingsPath : DEFAULT_SETTINGS_PATH;
  const displayName = identity?.name?.trim() || DEFAULT_IDENTITY_NAME;
  const displaySubtitle = identity?.subtitle?.trim() || DEFAULT_IDENTITY_SUBTITLE;
  const isMac = isEffectiveMacPlatform(platform);
  const settingsShortcut = isMac ? "⌘," : "Ctrl+,";
  const settingsAriaKeyShortcut = isMac ? "Meta+," : "Control+,";
  const themeStatusLabel =
    theme === "system"
      ? `Auto (${resolvedTheme === "dark" ? "Dark" : "Light"})`
      : theme === "dark"
        ? "Dark"
        : "Light";

  return (
    <V1Boundary data-rail-account="" style={{ display: "contents" }}>
      <Menu>
        <MenuTrigger
          render={
            <button
              type="button"
              aria-label="Account and settings"
              title="Account and settings"
              data-active={active || undefined}
              aria-current={active ? "page" : undefined}
              className="flex size-[30px] shrink-0 cursor-pointer items-center justify-center rounded-lg hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring data-[active=true]:bg-accent data-popup-open:bg-accent"
            />
          }
        >
          <span
            aria-hidden
            className="flex size-[22px] items-center justify-center rounded-full bg-muted text-muted-foreground"
          >
            <UserRoundIcon className="size-3.5" />
          </span>
        </MenuTrigger>
        <MenuPopup side="right" align="end" className="w-[16rem] min-w-[248px]">
          <div
            data-rail-account-header=""
            className="flex items-center gap-2.5 px-2 py-1.5 select-none"
          >
            <span
              aria-hidden
              className="flex size-7 shrink-0 items-center justify-center rounded-full bg-muted text-muted-foreground ring-1 ring-border/60"
            >
              <UserRoundIcon className="size-3.5" />
            </span>
            <div className="min-w-0 flex-1">
              <div
                data-rail-account-name=""
                className="truncate text-sm font-medium leading-tight text-foreground"
              >
                {displayName}
              </div>
              <div
                data-rail-account-subtitle=""
                className="truncate text-xs leading-tight text-muted-foreground"
              >
                {displaySubtitle}
              </div>
            </div>
          </div>

          <MenuSeparator />

          <MenuGroup>
            <MenuItem
              data-rail-account-action="settings"
              aria-keyshortcuts={settingsAriaKeyShortcut}
              onClick={() => onOpen(primarySettingsPath)}
            >
              <SettingsIcon />
              <span>Settings</span>
              <MenuShortcut aria-hidden="true">{settingsShortcut}</MenuShortcut>
            </MenuItem>
            <MenuItem
              data-rail-account-action="shortcuts"
              onClick={() => onOpen(KEYBINDINGS_SETTINGS_PATH)}
            >
              <KeyboardIcon />
              <span>Keyboard shortcuts</span>
            </MenuItem>
          </MenuGroup>

          <MenuSeparator />

          <MenuGroup>
            <MenuGroupLabel className="flex items-center justify-between px-2 pt-1 pb-1 text-[11px] font-medium text-muted-foreground">
              <span>Theme</span>
              <span data-rail-account-theme-status="" className="font-normal text-muted-foreground">
                {themeStatusLabel}
              </span>
            </MenuGroupLabel>
            <div className="px-1.5 pb-1">
              <MenuRadioGroup
                aria-label="Theme"
                className="grid grid-cols-3 gap-0.5 rounded-md bg-foreground/[0.05] p-0.5 ring-1 ring-border/50 dark:bg-foreground/[0.06]"
                value={theme}
                onValueChange={(next) => {
                  if (isThemeMode(next)) setTheme(next);
                }}
              >
                {THEME_OPTIONS.map((option) => {
                  const Icon = option.icon;
                  return (
                    <MenuRadioItem
                      key={option.value}
                      value={option.value}
                      closeOnClick={false}
                      data-rail-account-theme={option.value}
                      className="min-h-6 min-w-0 justify-center overflow-hidden rounded-[5px] px-1.5 py-1 text-xs font-medium text-muted-foreground transition-colors sm:min-h-6 sm:text-xs [&_svg]:mx-0 data-checked:bg-popover data-checked:text-foreground data-checked:shadow-xs data-checked:ring-1 data-checked:ring-border/70 dark:data-checked:bg-foreground/[0.14] dark:data-checked:ring-foreground/15 data-highlighted:bg-accent data-highlighted:text-accent-foreground data-highlighted:ring-1 data-highlighted:ring-ring/60 data-checked:data-highlighted:bg-popover data-checked:data-highlighted:ring-ring/60 dark:data-checked:data-highlighted:bg-foreground/[0.16] dark:data-checked:data-highlighted:ring-ring/70"
                    >
                      <span className="inline-flex w-full items-center justify-center gap-1 whitespace-nowrap">
                        <Icon className="size-3.5 shrink-0" />
                        <span>{option.label}</span>
                      </span>
                    </MenuRadioItem>
                  );
                })}
              </MenuRadioGroup>
            </div>
          </MenuGroup>

          {build !== null ? (
            <>
              <MenuSeparator />
              <MenuItem
                data-rail-account-build=""
                aria-label={`About GOAT (${build})`}
                onClick={() => onOpen(ABOUT_SETTINGS_PATH)}
                className="text-xs text-muted-foreground sm:text-xs"
              >
                <InfoIcon className="size-3.5 shrink-0" />
                <span className="min-w-0 flex-1 truncate font-mono text-xs">{build}</span>
              </MenuItem>
            </>
          ) : null}
        </MenuPopup>
      </Menu>
    </V1Boundary>
  );
}
