import "~/i18n/groups/office";
import type { CellAddr, Selection } from "@betteroffice/xlsx/headless";
import type { OfficePackBlobs } from "../office-pack/officePackFiles";
import { webT } from "~/timeline/webI18n";
import type { WorkbookView } from "./officePreviewProtocol";
import { PreviewError } from "./previewFailure";
import type { SheetLayout, SheetMethods, SheetTab } from "./sheet-protocol";
import { createWorkerClient } from "./worker-rpc";

export type SpreadsheetClient = ReturnType<typeof createWorkerClient<SheetMethods>>;

export interface OpenedSpreadsheet {
  readonly engine: SpreadsheetClient;
  readonly tabs: readonly SheetTab[];
  readonly layout: SheetLayout;
  readonly target?: CellAddr | undefined;
  readonly selection?: Selection | undefined;
  readonly generation: number;
}

export interface SpreadsheetSessionSnapshot {
  readonly opened: OpenedSpreadsheet | null;
  readonly error?: string | undefined;
}

export interface SpreadsheetSession {
  subscribe(listener: () => void): () => void;
  snapshot(): SpreadsheetSessionSnapshot;
  show(sheet: number, target?: CellAddr): void;
  navigateByName(name: string, cell: CellAddr): void;
  recordSelection(sheet: number, selection: Selection): void;
  setScrollerElement(el: HTMLDivElement | null): void;
}

interface RestartRequest {
  readonly sheet: number;
  readonly target?: CellAddr | undefined;
  readonly error?: string | undefined;
}

export function createSpreadsheetSession(deps: {
  readonly bytes: ArrayBuffer;
  readonly pack: OfficePackBlobs;
  readonly view: WorkbookView;
  readonly onDetails: (text: string) => void;
  readonly onError: (cause: unknown) => void;
}): SpreadsheetSession {
  let snapshot: SpreadsheetSessionSnapshot = { opened: null, error: undefined };
  const listeners = new Set<() => void>();
  const publish = (next: SpreadsheetSessionSnapshot) => {
    snapshot = next;
    for (const listener of listeners) listener();
  };

  let started = false;
  let generation = 0;
  let openController: AbortController | null = null;
  let pickingController: AbortController | null = null;
  let engine: SpreadsheetClient | null = null;
  let scrollerEl: HTMLDivElement | null = null;
  let lastSelection: { readonly sheet: number; readonly selection: Selection } | undefined;

  const stopWorker = () => {
    openController?.abort();
    openController = null;
    pickingController?.abort();
    pickingController = null;
    engine?.close();
    engine = null;
  };

  const teardown = () => {
    stopWorker();
    started = false;
  };

  const openWorker = (resume?: RestartRequest) => {
    stopWorker();
    const activeController = new AbortController();
    openController = activeController;
    const worker = new Worker(new URL("./spreadsheet.worker.ts", import.meta.url), {
      type: "module",
    });
    const activeEngine = createWorkerClient<SheetMethods>(worker);
    engine = activeEngine;

    const fail = (cause: unknown) => {
      if (!activeController.signal.aborted) deps.onError(cause);
    };
    worker.addEventListener("error", fail);
    worker.addEventListener("messageerror", fail);

    const buffer = deps.bytes.slice(0);
    void activeEngine
      .call(
        "open",
        { bytes: buffer, view: deps.view, pack: deps.pack },
        { transfer: [buffer], signal: activeController.signal },
      )
      .then(async (value) => {
        if (activeController.signal.aborted) return;
        if (!value) throw new PreviewError({ code: "workbook-no-visible-sheets" });
        let opened: OpenedSpreadsheet = {
          ...value,
          engine: activeEngine,
          generation: ++generation,
        };
        let error = resume?.error;
        if (resume && resume.sheet === value.layout.info.activeSheet) {
          opened = { ...opened, target: resume.target };
        } else if (resume) {
          const layout = await activeEngine
            .call("show", { sheet: resume.sheet }, { signal: activeController.signal })
            .catch(() => undefined);
          if (activeController.signal.aborted) return;
          if (layout) {
            opened = { ...opened, layout, target: resume.target };
          } else {
            error = webT("office.sheet.openFailed");
            // The new worker stopped too: reopen once more on its default sheet, which needs no switch.
            if (activeEngine.failed()) {
              openWorker({ sheet: value.layout.info.activeSheet, error });
              return;
            }
          }
        }
        if (activeController.signal.aborted) return;

        // A reopened workbook keeps the sheet still on screen where the reader has scrolled and selected it.
        const sheet = opened.layout.info.activeSheet;
        if (resume && !opened.target && scrollerEl?.dataset.sheet === `${sheet}`) {
          opened = {
            ...opened,
            selection: lastSelection?.sheet === sheet ? lastSelection.selection : undefined,
            layout: {
              ...opened.layout,
              info: {
                ...opened.layout.info,
                initialScrollX: scrollerEl.scrollLeft,
                initialScrollY: scrollerEl.scrollTop,
              },
            },
          };
        }
        publish({ opened, error });
        deps.onDetails(
          webT(value.tabs.length === 1 ? "office.sheet.countOne" : "office.sheet.countOther", {
            count: String(value.tabs.length),
          }),
        );
      })
      .catch(fail);
  };

  const show = (sheet: number, target?: CellAddr) => {
    const current = snapshot.opened;
    if (!current) return;
    pickingController?.abort();
    pickingController = null;
    if (current.engine.failed()) {
      openWorker({ sheet, target });
      return;
    }
    if (sheet === current.layout.info.activeSheet) return;
    const activePicking = new AbortController();
    pickingController = activePicking;
    void current.engine
      .call("show", { sheet }, { signal: activePicking.signal })
      .then((layout) => {
        if (activePicking.signal.aborted) return;
        publish({
          opened: {
            ...current,
            layout,
            target,
            selection: undefined,
            generation: ++generation,
          },
          error: undefined,
        });
      })
      .catch(() => {
        if (activePicking.signal.aborted) return;
        const error = webT("office.sheet.openFailed");
        publish({ opened: current, error });
        if (current.engine.failed()) {
          openWorker({ sheet: current.layout.info.activeSheet, error });
        }
      });
  };

  return {
    subscribe(listener) {
      listeners.add(listener);
      if (listeners.size === 1 && !started) {
        started = true;
        openWorker();
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          queueMicrotask(() => {
            if (listeners.size === 0) teardown();
          });
        }
      };
    },
    snapshot: () => snapshot,
    show,
    navigateByName(name, cell) {
      const current = snapshot.opened;
      if (!current) return;
      const tab = current.tabs.find((item) => item.name.toLowerCase() === name.toLowerCase());
      if (tab) show(tab.index, cell);
    },
    recordSelection(sheet, selection) {
      lastSelection = { sheet, selection };
    },
    setScrollerElement(el) {
      scrollerEl = el;
    },
  };
}
