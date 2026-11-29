// GOAT v1 apps/desktop/src/preview/ManagerErrors.ts:3-28,64-88,111-127 @ 916b5ccc1b2 (and Manager.ts:348-362 for
// attempt / attemptPromise), adapted: plain Error subclasses (no Effect Schema) with v1's _tag, fields and
// messages. Only the errors slice 1 raises are here;
// v1's main-window-closed, recording and artifact errors come with capture/recording (slice 2).

export class PreviewTabNotFoundError extends Error {
  readonly _tag = "PreviewTabNotFoundError";
  readonly tabId: string;
  constructor(input: { readonly tabId: string }) {
    super(`Preview tab not found: ${input.tabId}`);
    this.name = this._tag;
    this.tabId = input.tabId;
  }
}

export class PreviewWebContentsNotFoundError extends Error {
  readonly _tag = "PreviewWebContentsNotFoundError";
  readonly tabId: string;
  readonly webContentsId: number;
  constructor(input: { readonly tabId: string; readonly webContentsId: number }) {
    super(`WebContents ${input.webContentsId} not found for preview tab ${input.tabId}`);
    this.name = this._tag;
    this.tabId = input.tabId;
    this.webContentsId = input.webContentsId;
  }
}

export class PreviewWebviewNotInitializedError extends Error {
  readonly _tag = "PreviewWebviewNotInitializedError";
  readonly tabId: string;
  constructor(input: { readonly tabId: string }) {
    super(`Preview tab "${input.tabId}" has no webview registered`);
    this.name = this._tag;
    this.tabId = input.tabId;
  }
}

export interface PreviewOperationContext {
  readonly operation: string;
  readonly tabId?: string;
  readonly webContentsId?: number;
}

export class PreviewOperationError extends Error {
  readonly _tag = "PreviewOperationError";
  readonly operation: string;
  readonly tabId: string | undefined;
  readonly webContentsId: number | undefined;
  constructor(input: PreviewOperationContext & { readonly cause: unknown }) {
    const context = [
      input.tabId === undefined ? undefined : `tab ${input.tabId}`,
      input.webContentsId === undefined ? undefined : `WebContents ${input.webContentsId}`,
    ].filter((value): value is string => value !== undefined);
    super(
      `Desktop preview operation failed: ${input.operation}${context.length === 0 ? "" : ` (${context.join(", ")})`}`,
      { cause: input.cause },
    );
    this.name = this._tag;
    this.operation = input.operation;
    this.tabId = input.tabId;
    this.webContentsId = input.webContentsId;
  }

  static toTimelineMessage(error: PreviewOperationError): string {
    return error.cause instanceof Error ? error.cause.message : String(error.cause);
  }
}

export const isPreviewOperationError = (value: unknown): value is PreviewOperationError =>
  value instanceof PreviewOperationError;

export class PreviewAutomationDevToolsOpenError extends Error {
  readonly _tag = "PreviewAutomationDevToolsOpenError";
  readonly webContentsId: number;
  constructor(input: { readonly webContentsId: number }) {
    super(
      `Close preview DevTools before using agent browser control for WebContents ${input.webContentsId}`,
    );
    this.name = this._tag;
    this.webContentsId = input.webContentsId;
  }
}

export class PreviewAutomationDebuggerAttachedError extends Error {
  readonly _tag = "PreviewAutomationDebuggerAttachedError";
  readonly webContentsId: number;
  constructor(input: { readonly webContentsId: number }) {
    super(
      `Preview control cannot attach to WebContents ${input.webContentsId} because another debugger owns it`,
    );
    this.name = this._tag;
    this.webContentsId = input.webContentsId;
  }
}

export type PreviewManagerError =
  | PreviewTabNotFoundError
  | PreviewWebContentsNotFoundError
  | PreviewWebviewNotInitializedError
  | PreviewOperationError
  | PreviewAutomationDevToolsOpenError
  | PreviewAutomationDebuggerAttachedError;

/** v1 Manager attempt: runs an Electron call, turning a throw into PreviewOperationError. */
export const attempt = <A>(context: PreviewOperationContext, evaluate: () => A): A => {
  try {
    return evaluate();
  } catch (cause) {
    throw new PreviewOperationError({ ...context, cause });
  }
};

/** v1 Manager attemptPromise. */
export const attemptPromise = async <A>(
  context: PreviewOperationContext,
  evaluate: () => PromiseLike<A>,
): Promise<A> => {
  try {
    return await evaluate();
  } catch (cause) {
    throw new PreviewOperationError({ ...context, cause });
  }
};
