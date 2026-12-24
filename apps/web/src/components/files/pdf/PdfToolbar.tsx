import { useGT } from "gt-react";
import { useState, type ReactNode } from "react";
import {
  ArrowRightLeftIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  MaximizeIcon,
  MinusIcon,
  PlusIcon,
  RefreshCwIcon,
  SearchIcon,
} from "~/components/solar";
import { Menu, MenuItem, MenuPopup, MenuTrigger } from "~/components/ui/menu";
import { Button } from "~/components/ui/button";
import { Input } from "~/components/ui/input";
import { Tooltip, TooltipPopup, TooltipTrigger } from "~/components/ui/tooltip";
import type { PdfZoom } from "./pdfLayout";
import { useImeSafeFormProps } from "../../../ui-state/imeForm.ts";
import "../../../i18n/groups/fileView.ts";
import { useWebT } from "../../../i18n/index.ts";

export function PdfIconButton(props: {
  label: string;
  disabled?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            variant="ghost"
            size="icon-xs"
            aria-label={props.label}
            disabled={props.disabled}
            onClick={props.onClick}
          />
        }
      >
        {props.children}
      </TooltipTrigger>
      <TooltipPopup>{props.label}</TooltipPopup>
    </Tooltip>
  );
}

export function PdfPageInput(props: {
  page: number;
  count: number;
  navigate: (page: number) => void;
}) {
  const t = useWebT();
  const imeForm = useImeSafeFormProps();
  const [draft, setDraft] = useState(String(props.page));
  const commit = () => {
    const value = Number(draft);
    if (Number.isInteger(value) && value >= 1 && value <= props.count) props.navigate(value);
    else setDraft(String(props.page));
  };
  return (
    <form {...imeForm}
      onSubmit={(event) => {
        event.preventDefault();
        commit();
      }}
      className="w-10 shrink-0 @sm/pdf:w-14"
    >
      <Input
        aria-label={t("fileView.pdf.pageNumber")}
        size="compact"
        type="number"
        min={1}
        max={props.count}
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={commit}
      />
    </form>
  );
}

export function PdfToolbar(props: {
  page: number;
  count: number;
  scale: number;
  navigate: (page: number) => void;
  zoom: (zoom: PdfZoom) => void;
  find: () => void;
  reload: () => void;
  trailingAction?: ReactNode;
}) {
  const t = useWebT();
  const gt = useGT();
  return (
    <div
      role="toolbar"
      aria-label={t("fileView.pdf.controls")}
      data-glass-layer
      className="@container/pdf flex h-9 shrink-0 items-center border-b border-border bg-background px-1 text-xs"
    >
      <div className="flex min-w-0 flex-1 items-center overflow-x-auto whitespace-nowrap [scrollbar-width:none] @sm/pdf:gap-1">
        <PdfIconButton
          label={t("fileView.pdf.previousPage")}
          disabled={props.page <= 1}
          onClick={() => props.navigate(props.page - 1)}
        >
          <ChevronLeftIcon />
        </PdfIconButton>
        <PdfPageInput
          key={props.page}
          page={props.page}
          count={props.count}
          navigate={props.navigate}
        />
        <span aria-label={t(props.count === 1 ? "fileView.pdf.pagesOne" : "fileView.pdf.pagesOther", { count: props.count })} className="shrink-0 tabular-nums">
          / {props.count}
        </span>
        <PdfIconButton
          label={t("fileView.pdf.nextPage")}
          disabled={props.page >= props.count}
          onClick={() => props.navigate(props.page + 1)}
        >
          <ChevronRightIcon />
        </PdfIconButton>
        <PdfIconButton
          label={t("chat.mediaZoomOut")}
          disabled={props.scale <= 0.1}
          onClick={() => props.zoom(props.scale / 1.25)}
        >
          <MinusIcon />
        </PdfIconButton>
        <Menu>
          <MenuTrigger render={<Button variant="ghost" size="xs" className="w-10 px-0 tabular-nums" />}>
            {Math.round(props.scale * 100)}%
          </MenuTrigger>
          <MenuPopup>
            <MenuItem onClick={() => props.zoom("fit-width")}><ArrowRightLeftIcon />{t("fileView.pdf.fitWidth")}</MenuItem>
            <MenuItem onClick={() => props.zoom("fit-page")}><MaximizeIcon />{t("fileView.pdf.fitPage")}</MenuItem>
          </MenuPopup>
        </Menu>
        <PdfIconButton
          label={t("chat.mediaZoomIn")}
          disabled={props.scale >= 5}
          onClick={() => props.zoom(props.scale * 1.25)}
        >
          <PlusIcon />
        </PdfIconButton>
        <div className="hidden items-center gap-1 @sm/pdf:flex">
          <PdfIconButton label={t("fileView.pdf.fitWidth")} onClick={() => props.zoom("fit-width")}>
            <ArrowRightLeftIcon />
          </PdfIconButton>
          <PdfIconButton label={t("fileView.pdf.fitPage")} onClick={() => props.zoom("fit-page")}>
            <MaximizeIcon />
          </PdfIconButton>
        </div>
      </div>
      <PdfIconButton label={gt("Find")} onClick={props.find}>
        <SearchIcon />
      </PdfIconButton>
      <PdfIconButton label={t("fileView.pdf.reload")} onClick={props.reload}>
        <RefreshCwIcon />
      </PdfIconButton>
      {props.trailingAction ? (
        <div className="ml-1 flex shrink-0 items-center border-l border-border pl-1">
          {props.trailingAction}
        </div>
      ) : null}
    </div>
  );
}
