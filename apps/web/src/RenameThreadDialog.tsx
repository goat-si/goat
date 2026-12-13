import { HostErrorText } from "./i18n/HostErrorText";
// GOAT 2 seam: Accessible modal dialog for renaming a thread from the Command Palette.
// Mounted once in V1AppRootOverlay alongside ConfirmDialogHost; callers await requestThreadRename(currentTitle).
import { useEffect, useId, useState } from "react";
import { create } from "zustand";
import { useWebT } from "./i18n/index.ts";
import { Button } from "./components/ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "./components/ui/dialog";
import { Input } from "./components/ui/input";
import { Label } from "./components/ui/label";
import { useImeSafeFormProps } from "./ui-state/imeForm.ts";

interface RenameRequest {
  readonly initialTitle: string;
  readonly resolve: (nextTitle: string | null) => void;
}

const useRenameRequestStore = create<{ request: RenameRequest | null }>(() => ({
  request: null,
}));

export function requestThreadRename(initialTitle: string): Promise<string | null> {
  useRenameRequestStore.getState().request?.resolve(null);
  return new Promise((resolve) => {
    useRenameRequestStore.setState({ request: { initialTitle, resolve } });
  });
}

function finishRename(nextTitle: string | null): void {
  const request = useRenameRequestStore.getState().request;
  useRenameRequestStore.setState({ request: null });
  request?.resolve(nextTitle);
}

export function RenameThreadDialogHost() {
  const request = useRenameRequestStore((state) => state.request);
  // ratchet-allow react-effect-hooks -- resolves pending rename promise cleanly if host unmounts
  useEffect(() => () => finishRename(null), []);
  return request ? <RenameThreadDialog initialTitle={request.initialTitle} /> : null;
}

function RenameThreadDialog({ initialTitle }: { readonly initialTitle: string }) {
  const imeForm = useImeSafeFormProps();
  const tr = useWebT();
  const inputId = useId();
  const [title, setTitle] = useState(initialTitle);
  const [error, setError] = useState<string | null>(null);

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) finishRename(null);
      }}
    >
      <DialogPopup data-rename-thread-dialog="" className="sm:max-w-sm">
        <form {...imeForm}
          className="flex min-h-0 flex-col"
          onSubmit={(event) => {
            event.preventDefault();
            const trimmed = title.trim();
            if (trimmed.length === 0) {
              setError(tr("thread.rename.emptyError"));
              return;
            }
            finishRename(trimmed);
          }}
        >
          <DialogHeader>
            <DialogTitle>{tr("thread.rename.title")}</DialogTitle>
            <DialogDescription>{tr("thread.rename.description")}</DialogDescription>
          </DialogHeader>
          <DialogPanel>
            <div className="flex flex-col gap-2">
              <Label htmlFor={inputId}>{tr("thread.rename.label")}</Label>
              <Input
                nativeInput
                id={inputId}
                autoFocus
                data-rename-thread-input=""
                placeholder={tr("thread.rename.placeholder")}
                value={title}
                onChange={(event) => {
                  setTitle(event.target.value);
                  if (error !== null) setError(null);
                }}
              />
              {error ? (
                <p role="alert" className="text-xs text-destructive-foreground">
                  <HostErrorText message={error} />
                </p>
              ) : null}
            </div>
          </DialogPanel>
          <DialogFooter>
            <Button type="button" variant="outline" onClick={() => finishRename(null)}>
              {tr("thread.rename.cancel")}
            </Button>
            <Button type="submit" data-rename-thread-submit="">
              {tr("thread.rename.save")}
            </Button>
          </DialogFooter>
        </form>
      </DialogPopup>
    </Dialog>
  );
}
