// GOAT 2 seam (lane F, owner 2026-11-30): the rail's account avatar, where the settings gear was (owner: the avatar
// replaces the gear on the bot-home boards; its menu boards A1/A2 are not exported yet, and v1 has no account menu: v1's
// DestinationRail ends with a Settings link, DestinationRail.tsx:714-725 @916b5ccc1b2). Until the person's identity
// exists (PRD part10/identity.md: the owner's name and avatar) it draws v1's user glyph in a round avatar. Its menu is
// v1's Menu (lifted ui/menu.tsx, as SidebarPriorityHeader uses it) with GOAT 2's live Settings sections and the build.
// The rail keeps its own Usage and Pull requests items, so the menu does not repeat them.
import { UserRoundIcon } from "../../components/solar/index.tsx";
import { Menu, MenuGroup, MenuGroupLabel, MenuItem, MenuPopup, MenuSeparator, MenuTrigger } from "../../components/ui/menu";
import { V1Boundary } from "../V1Boundary";

export interface RailAccountSection {
  readonly path: string;
  readonly label: string;
}

export function RailAccountMenu({ sections, active, build, onOpen }: {
  readonly sections: ReadonlyArray<RailAccountSection>;
  /** Settings is open (the avatar shows as the current place, as the gear did). */
  readonly active: boolean;
  /** The build line at the end of the menu ("<commit> · <branch>", or "Demo"); none when unknown. */
  readonly build: string | null;
  readonly onOpen: (path: string) => void;
}) {
  return (
    <V1Boundary data-rail-account="" style={{ display: "contents" }}>
      <Menu>
        <MenuTrigger
          render={
            <button
              type="button"
              aria-label="Account and settings"
              title="Account and settings"
              data-active={active}
              aria-current={active ? "page" : undefined}
              className="flex size-[30px] shrink-0 cursor-pointer items-center justify-center rounded-lg hover:bg-accent data-[active=true]:bg-accent"
            />
          }
        >
          <span aria-hidden className="flex size-[22px] items-center justify-center rounded-full bg-muted text-muted-foreground">
            <UserRoundIcon className="size-3.5" />
          </span>
        </MenuTrigger>
        <MenuPopup side="right" align="end">
          <MenuGroup>
            <MenuGroupLabel>Settings</MenuGroupLabel>
            {sections.map((section) => (
              <MenuItem key={section.path} onClick={() => onOpen(section.path)}>
                {section.label}
              </MenuItem>
            ))}
          </MenuGroup>
          {build !== null ? (
            <>
              <MenuSeparator />
              <MenuItem disabled data-rail-account-build="">{build}</MenuItem>
            </>
          ) : null}
        </MenuPopup>
      </Menu>
    </V1Boundary>
  );
}
