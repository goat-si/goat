// Shared first-dispatch helper: target a newly linked or chosen machine in New Chat,
// wake an idle Pen 2 peer seamlessly (#5517 Bug 3), open New Chat, focus the composer,
// and surface a one-shot highlight + screen-reader confirmation on the Run-on control.
import { useSyncExternalStore } from "react";
import type { MachineRef, Project as WireProject } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import { targetNewThreadMachine, targetNewThreadOnMachine } from "../newThreadDraft.ts";
import { recordRecentNewThreadMachine } from "../newThreadMachines.ts";
import { currentPalettePort } from "../palette/palettePort.ts";

export interface MachineDispatchHighlight {
  readonly nodeId: string;
  readonly name: string;
  readonly seq: number;
}

const HIGHLIGHT_MS = 2600;
let highlight: MachineDispatchHighlight | null = null;
let highlightSeq = 0;
let highlightTimer: ReturnType<typeof setTimeout> | null = null;
const highlightListeners = new Set<() => void>();

function emitHighlight(): void {
  for (const listener of highlightListeners) listener();
}

export function markMachineDispatchHighlight(machine: MachineRef): void {
  if (highlightTimer !== null) clearTimeout(highlightTimer);
  highlightSeq += 1;
  highlight = { nodeId: machine.nodeId, name: machine.name.trim() || machine.nodeId, seq: highlightSeq };
  emitHighlight();
  highlightTimer = setTimeout(() => {
    highlightTimer = null;
    highlight = null;
    emitHighlight();
  }, HIGHLIGHT_MS);
}

export function clearMachineDispatchHighlight(): void {
  if (highlightTimer !== null) {
    clearTimeout(highlightTimer);
    highlightTimer = null;
  }
  if (highlight === null) return;
  highlight = null;
  emitHighlight();
}

function subscribeHighlight(listener: () => void): () => void {
  highlightListeners.add(listener);
  return () => {
    highlightListeners.delete(listener);
  };
}

function readHighlight(): MachineDispatchHighlight | null {
  return highlight;
}

export function useMachineDispatchHighlight(): MachineDispatchHighlight | null {
  return useSyncExternalStore(subscribeHighlight, readHighlight, () => null);
}

export interface DispatchToMachineOptions {
  readonly project?: WireProject | null;
  readonly client?: Pick<HostClient, "openMachine"> | null;
  readonly focusComposer?: boolean;
  readonly onBeforeOpen?: () => void;
}

/**
 * One-click handoff to start a thread on `machine` (optionally inside `project`):
 * dials an idle peer if a client is supplied, updates New Chat draft + Recent list,
 * arms the one-shot Run-on confirmation ring, opens New Chat, and focuses the composer.
 */
export function dispatchToMachine(machine: MachineRef, options?: DispatchToMachineOptions): void {
  if (options?.client?.openMachine) {
    void options.client.openMachine(machine);
  }
  recordRecentNewThreadMachine(machine.nodeId);
  if (options?.project) {
    targetNewThreadOnMachine(machine, options.project);
  } else {
    targetNewThreadMachine(machine);
  }
  markMachineDispatchHighlight(machine);
  options?.onBeforeOpen?.();
  currentPalettePort()?.openNewThread();
  if (options?.focusComposer !== false && typeof requestAnimationFrame === "function") {
    requestAnimationFrame(() => {
      document.querySelector<HTMLElement>('[data-testid="composer-editor"]')?.focus();
    });
  }
}
