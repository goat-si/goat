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

export class PreviewMainWindowClosedError extends Error {
  readonly _tag = "PreviewMainWindowClosedError";
  readonly tabId: string;
  constructor(input: { readonly tabId: string }) {
    super(`Cannot start preview frame capture while the main window is closed: ${input.tabId}`);
    this.name = this._tag;
    this.tabId = input.tabId;
  }
}

export class PreviewRecordingArmConflictError extends Error {
  readonly _tag = "PreviewRecordingArmConflictError";
  readonly tabId: string;
  readonly webContentsId: number;
  readonly armedTabId: string;
  constructor(input: { readonly tabId: string; readonly webContentsId: number; readonly armedTabId: string }) {
    super(
      `Preview tab ${input.armedTabId} is still claiming the capture stream, so recording could not start for tab ${input.tabId}`,
    );
    this.name = this._tag;
    this.tabId = input.tabId;
    this.webContentsId = input.webContentsId;
    this.armedTabId = input.armedTabId;
  }
}

export class PreviewRecordingCaptureUnavailableError extends Error {
  readonly _tag = "PreviewRecordingCaptureUnavailableError";
  readonly tabId: string;
  readonly webContentsId: number;
  constructor(input: { readonly tabId: string; readonly webContentsId: number }) {
    super(`Preview recording capture is unavailable for tab ${input.tabId} in WebContents ${input.webContentsId}`);
    this.name = this._tag;
    this.tabId = input.tabId;
    this.webContentsId = input.webContentsId;
  }
}

export interface PreviewOperationContext {
  readonly operation: string;
  readonly tabId?: string;
  readonly webContentsId?: number;
  readonly artifactPath?: string;
}

export class PreviewOperationError extends Error {
  readonly _tag = "PreviewOperationError";
  readonly operation: string;
  readonly tabId: string | undefined;
  readonly webContentsId: number | undefined;
  readonly artifactPath: string | undefined;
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
    this.artifactPath = input.artifactPath;
  }

  static toTimelineMessage(error: PreviewOperationError): string {
    return error.cause instanceof Error ? error.cause.message : String(error.cause);
  }
}

export const isPreviewOperationError = (value: unknown): value is PreviewOperationError =>
  value instanceof PreviewOperationError;

export class PreviewArtifactPathOutsideDirectoryError extends Error {
  readonly _tag = "PreviewArtifactPathOutsideDirectoryError";
  readonly artifactPath: string;
  readonly artifactDirectory: string;
  constructor(input: { readonly artifactPath: string; readonly artifactDirectory: string }) {
    super(`Preview artifact path ${input.artifactPath} is outside ${input.artifactDirectory}`);
    this.name = this._tag;
    this.artifactPath = input.artifactPath;
    this.artifactDirectory = input.artifactDirectory;
  }
}

export class PreviewArtifactImageLoadError extends Error {
  readonly _tag = "PreviewArtifactImageLoadError";
  readonly artifactPath: string;
  constructor(input: { readonly artifactPath: string }) {
    super(`Preview artifact could not be loaded as an image: ${input.artifactPath}`);
    this.name = this._tag;
    this.artifactPath = input.artifactPath;
  }
}

// Keep diagnostics in sync with crates/goat2-contracts/src/screen_relay.rs. Never include page data.
export interface CaptureRefusalDiagnostic {
  readonly rule:
    | "mask_moved" | "page_changed" | "change_beside_hidden" | "frame_navigated" | "frame_transform" | "page_unreadable"
    | "no_control_session" | "secret_fill_fence" | "image_masking";
  /** What had to stay hidden: nothing (none) when the page could not be read or changed too much to tell. */
  readonly category: "sensitive_field" | "secret_text" | "hidden_frame" | "none";
  readonly phase: "prepare" | "verify" | "mask";
  readonly elementRole: "field" | "text" | "iframe" | "none";
  readonly frameKind: "top" | "same_process" | "cross_process" | "none";
}

export type PreviewCaptureRedactionSubreason =
  | "subframe-navigated"
  | "top-frame-navigated"
  | "mask-broken";

// Refuse screenshots whenever the masks cannot be verified.
export class PreviewCaptureRedactionError extends Error {
  readonly _tag = "PreviewCaptureRedactionError";
  readonly tabId: string;
  readonly webContentsId: number;
  readonly reason: "no-control-session" | "mask-failed" | "verification-mismatch";
  readonly subreason: PreviewCaptureRedactionSubreason | undefined;
  readonly navigatedFrameIds: ReadonlyArray<string> | undefined;
  readonly diagnostic: CaptureRefusalDiagnostic;
  constructor(
    input: {
      readonly tabId: string;
      readonly webContentsId: number;
      readonly reason: PreviewCaptureRedactionError["reason"];
      readonly subreason?: PreviewCaptureRedactionSubreason;
      readonly navigatedFrameIds?: ReadonlyArray<string>;
      readonly diagnostic?: CaptureRefusalDiagnostic;
    },
    options?: { readonly cause?: unknown },
  ) {
    super(
      `Preview screenshot refused (${input.reason}${input.subreason ? `:${input.subreason}` : ""}) for tab ${input.tabId}, WebContents ${input.webContentsId}`,
      options?.cause === undefined ? undefined : { cause: options.cause },
    );
    this.name = this._tag;
    this.tabId = input.tabId;
    this.webContentsId = input.webContentsId;
    this.reason = input.reason;
    this.subreason = input.subreason;
    this.navigatedFrameIds = input.navigatedFrameIds;
    this.diagnostic = input.diagnostic ?? {
      rule: input.reason === "no-control-session" ? "no_control_session" : "page_unreadable",
      category: "none", phase: "prepare", elementRole: "none", frameKind: "none",
    };
  }
}

export class CapturePageTimeoutError extends Error {
  readonly _tag = "TimeoutError";
  constructor(timeoutMs: number) {
    super(`capturePage did not answer within ${timeoutMs} ms`);
    this.name = "TimeoutError";
  }
}

export const isCapturePageTimeout = (error: unknown): boolean =>
  error instanceof CapturePageTimeoutError || (error instanceof PreviewOperationError && error.cause instanceof CapturePageTimeoutError);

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
  | PreviewMainWindowClosedError
  | PreviewRecordingArmConflictError
  | PreviewRecordingCaptureUnavailableError
  | PreviewOperationError
  | PreviewArtifactPathOutsideDirectoryError
  | PreviewArtifactImageLoadError
  | PreviewCaptureRedactionError
  | PreviewAutomationDevToolsOpenError
  | PreviewAutomationDebuggerAttachedError;

export const attempt = <A>(context: PreviewOperationContext, evaluate: () => A): A => {
  try {
    return evaluate();
  } catch (cause) {
    throw new PreviewOperationError({ ...context, cause });
  }
};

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
