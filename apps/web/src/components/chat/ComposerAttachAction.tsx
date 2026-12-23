import { useRef, type Ref } from "react";

import { LockIcon, PaperclipIcon, PlusIcon } from "~/components/solar";
import { useWebT } from "../../i18n/index.ts";
import { Button } from "../ui/button";
import { Menu, MenuItem, MenuPopup, MenuTrigger } from "../ui/menu";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";

export function ComposerAttachInput({
  ref,
  addComposerAttachments,
  focusComposer,
}: {
  readonly ref: Ref<HTMLInputElement>;
  readonly addComposerAttachments: (files: File[]) => Promise<boolean>;
  readonly focusComposer: () => void;
}) {
  return (
    <input
      ref={ref}
      type="file"
      multiple
      className="hidden"
      onChange={(event) => {
        const files = Array.from(event.currentTarget.files ?? []);
        event.currentTarget.value = "";
        void addComposerAttachments(files).then((inserted) => {
          if (!inserted) focusComposer();
        });
      }}
    />
  );
}

export function ComposerAttachButton({ onOpenPicker }: { readonly onOpenPicker: () => void }) {
  const t = useWebT();
  const label = t("composer.attachFiles");
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            onPointerDown={(event) => event.preventDefault()}
            onClick={onOpenPicker}
            aria-label={label}
          />
        }
      >
        <PlusIcon />
      </TooltipTrigger>
      <TooltipPopup>{label}</TooltipPopup>
    </Tooltip>
  );
}

/** The same button in the same place; it asks whether to add files or a secret. */
function ComposerAttachMenu({
  onOpenPicker,
  onAddSecret,
}: {
  readonly onOpenPicker: () => void;
  readonly onAddSecret: () => void;
}) {
  const t = useWebT();
  return (
    <Menu>
      <Tooltip>
        <TooltipTrigger
          render={
            <MenuTrigger
              aria-label={t("composer.attachMenu")}
              data-composer-attach-menu="true"
              render={<Button type="button" variant="ghost" size="icon-sm" />}
            />
          }
        >
          <PlusIcon />
        </TooltipTrigger>
        <TooltipPopup>{t("composer.attachMenu")}</TooltipPopup>
      </Tooltip>
      <MenuPopup side="top" align="start">
        <MenuItem onClick={onOpenPicker}>
          <PaperclipIcon />
          {t("composer.attachMenuFiles")}
        </MenuItem>
        <MenuItem data-composer-add-secret="true" onClick={onAddSecret}>
          <LockIcon />
          {t("composer.attachMenuSecret")}
        </MenuItem>
      </MenuPopup>
    </Menu>
  );
}

export function ComposerAttachAction({
  onAddSecret,
  ...props
}: {
  readonly addComposerAttachments: (files: File[]) => Promise<boolean>;
  readonly focusComposer: () => void;
  readonly onAddSecret?: (() => void) | undefined;
}) {
  const input = useRef<HTMLInputElement>(null);
  const openPicker = () => input.current?.click();
  return (
    <>
      <ComposerAttachInput ref={input} {...props} />
      {onAddSecret ? (
        <ComposerAttachMenu onOpenPicker={openPicker} onAddSecret={onAddSecret} />
      ) : (
        <ComposerAttachButton onOpenPicker={openPicker} />
      )}
    </>
  );
}
