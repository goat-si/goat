import { HostErrorText } from "../../../../i18n/HostErrorText";
// Fail-closed, keyboard-accessible approval card for worktree setup-script SHA-256 digest approval.
// Clearly distinguishes first-time approval from digest mismatch, uses 100% EN/KO webT() keys, and avoids one-sided accent bars.
import { useState, type CSSProperties } from "react";
import { useWebT } from "../../../../i18n/index.ts";

const SANS = 'var(--font-sans, "SF Pro", system-ui, sans-serif)';
const MONO = 'var(--font-mono, "SF Mono", ui-monospace, monospace)';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const FAINT = "var(--goat2-faint, #8F8F8F)";
const WARN = "var(--goat2-status-warn, #C27A0E)";
const DANGER = "var(--goat2-danger-strong, #DC2626)";
const DANGER_TEXT = "var(--goat2-danger-text, #b42318)";

const SHA256_HEX_RE = /^[0-9a-f]{64}$/i;

/** Strict fail-closed SHA-256 hex digest validator (exactly 64 hexadecimal characters). */
export function isValidSha256Digest(value: string): boolean {
  return SHA256_HEX_RE.test(value.trim());
}

const textStyle = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: SANS,
  fontSize: size,
  lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

const monoStyle = (size: number, line: number, color: string): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: MONO,
  fontSize: size,
  fontVariantNumeric: "tabular-nums",
  lineHeight: `${line}px`,
});

export interface SetupScriptApprovalCardProps {
  /** Relative or workspace path of the setup script (e.g. ".goat/setup.sh" or "goat.json"). */
  readonly scriptPath: string;
  /** Optional project display name for context. */
  readonly projectName?: string | undefined;
  /** Optional worktree or branch name for context. */
  readonly worktreeName?: string | undefined;
  /** Full SHA-256 hex digest computed for the current setup script contents. */
  readonly digest: string;
  /** Previously approved SHA-256 digest when the script has changed since last approval. */
  readonly previousApprovedDigest?: string | null | undefined;
  /** Optional read-only preview of the setup script contents. */
  readonly scriptPreview?: string | null | undefined;
  /** True while approval or denial is being submitted to the host. */
  readonly busy?: boolean | undefined;
  /** Optional host refusal or error message; leaves retry enabled. */
  readonly error?: string | null | undefined;
  /** Invoked with the exact digest displayed in the card when the user approves execution. */
  readonly onApprove: (digest: string) => void;
  /** Invoked when the user declines running the setup script. */
  readonly onDeny: () => void;
}

export function SetupScriptApprovalCard(props: SetupScriptApprovalCardProps) {
  const {
    scriptPath,
    projectName,
    worktreeName,
    digest,
    previousApprovedDigest,
    scriptPreview,
    busy = false,
    error = null,
    onApprove,
    onDeny,
  } = props;
  const webT = useWebT();
  const [copiedDigest, setCopiedDigest] = useState<string | null>(null);

  const normalizedDigest = digest.trim();
  const isValidDigest = isValidSha256Digest(normalizedDigest);
  const normalizedPrevious = previousApprovedDigest?.trim() ?? "";
  const isDigestMismatch =
    isValidDigest &&
    normalizedPrevious.length > 0 &&
    normalizedPrevious.toLowerCase() !== normalizedDigest.toLowerCase();
  const isCopied = isValidDigest && copiedDigest !== null && copiedDigest === normalizedDigest;

  const targetParts = [projectName?.trim(), worktreeName?.trim()].filter(
    (part): part is string => part !== undefined && part.length > 0,
  );

  const handleCopyDigest = () => {
    if (!isValidDigest) return;
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(normalizedDigest).then(
        () => setCopiedDigest(normalizedDigest),
        () => {},
      );
      return;
    }
    setCopiedDigest(normalizedDigest);
  };

  const handleApproveClick = () => {
    if (busy || !isValidDigest) return;
    onApprove(normalizedDigest);
  };

  return (
    <section
      data-setup-script-approval-card=""
      data-approval-mode={isDigestMismatch ? "mismatch" : "first-time"}
      aria-label={webT("worktree.setupApproval.regionAria")}
      aria-busy={busy || undefined}
      style={{
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        borderRadius: 12,
        boxShadow: `${isDigestMismatch ? "var(--goat2-border-strong, #DADADA)" : "var(--goat2-border, #ECECEC)"} 0px 0px 0px 1px inset`,
        boxSizing: "border-box",
        display: "flex",
        flexDirection: "column",
        gap: 12,
        padding: 16,
        width: "100%",
      }}
    >
      <div style={{ alignItems: "flex-start", display: "flex", gap: 10, justifyContent: "space-between" }}>
        <div style={{ alignItems: "flex-start", display: "flex", flex: "1 1 0%", gap: 10, minWidth: 0 }}>
          <div
            aria-hidden
            style={{
              backgroundColor: isDigestMismatch ? WARN : "var(--goat2-status-info, #2F6FED)",
              borderRadius: 999,
              flexShrink: 0,
              height: 7,
              marginTop: 6,
              width: 7,
            }}
          />
          <div style={{ display: "flex", flex: "1 1 0%", flexDirection: "column", gap: 3, minWidth: 0 }}>
            <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}>
              <h2 style={{ ...textStyle(14, 20, INK, 600), margin: 0 }}>
                {isDigestMismatch
                  ? webT("worktree.setupApproval.titleChanged")
                  : webT("worktree.setupApproval.titleFirstTime")}
              </h2>
              {isDigestMismatch ? (
                <span
                  data-setup-script-mismatch-badge=""
                  style={{
                    backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
                    borderRadius: 6,
                    boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
                    color: WARN,
                    fontFamily: SANS,
                    fontSize: 11,
                    fontWeight: 600,
                    lineHeight: "15px",
                    paddingBlock: 2,
                    paddingInline: 6,
                    whiteSpace: "nowrap",
                  }}
                >
                  {webT("worktree.setupApproval.badgeMismatch")}
                </span>
              ) : null}
            </div>
            <p style={{ ...textStyle(12, 17, MUTED), margin: 0 }}>
              {isDigestMismatch
                ? webT("worktree.setupApproval.descriptionChanged")
                : webT("worktree.setupApproval.descriptionFirstTime")}
            </p>
          </div>
        </div>
      </div>

      <dl
        style={{
          backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
          borderRadius: 8,
          boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
          boxSizing: "border-box",
          display: "flex",
          flexDirection: "column",
          gap: 8,
          margin: 0,
          paddingBlock: 10,
          paddingInline: 12,
        }}
      >
        <div style={{ alignItems: "baseline", display: "flex", flexWrap: "wrap", gap: "4px 12px" }}>
          <dt style={{ ...textStyle(11, 16, FAINT, 500), minWidth: 116 }}>
            {webT("worktree.setupApproval.scriptPathLabel")}
          </dt>
          <dd
            data-setup-script-path=""
            style={{ ...monoStyle(12, 17, INK), margin: 0, overflowWrap: "anywhere" }}
          >
            {scriptPath}
          </dd>
        </div>

        {targetParts.length > 0 ? (
          <div style={{ alignItems: "baseline", display: "flex", flexWrap: "wrap", gap: "4px 12px" }}>
            <dt style={{ ...textStyle(11, 16, FAINT, 500), minWidth: 116 }}>
              {webT("worktree.setupApproval.targetLabel")}
            </dt>
            <dd
              data-setup-script-target=""
              style={{ ...textStyle(12, 17, INK, 500), margin: 0, overflowWrap: "anywhere" }}
            >
              {targetParts.join(" · ")}
            </dd>
          </div>
        ) : null}

        <div style={{ alignItems: "flex-start", display: "flex", flexWrap: "wrap", gap: "4px 12px" }}>
          <dt style={{ ...textStyle(11, 16, FAINT, 500), minWidth: 116, paddingTop: 2 }}>
            {webT("worktree.setupApproval.digestLabel")}
          </dt>
          <dd
            style={{
              alignItems: "center",
              display: "flex",
              flex: "1 1 200px",
              flexWrap: "wrap",
              gap: 8,
              justifyContent: "space-between",
              margin: 0,
              minWidth: 0,
            }}
          >
            <code
              data-setup-script-digest=""
              style={{
                ...monoStyle(11, 16, INK),
                overflowWrap: "anywhere",
                userSelect: "all",
              }}
            >
              {normalizedDigest}
            </code>
            <button
              type="button"
              data-setup-script-copy-digest=""
              disabled={!isValidDigest}
              aria-label={webT("worktree.setupApproval.copyDigestAria")}
              onClick={handleCopyDigest}
              className="transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#2F6FED)]"
              style={{
                alignItems: "center",
                backgroundColor: "var(--goat2-surface, #FFFFFF)",
                border: "none",
                borderRadius: 6,
                boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
                boxSizing: "border-box",
                cursor: isValidDigest ? "pointer" : "default",
                display: "inline-flex",
                flexShrink: 0,
                height: 24,
                opacity: isValidDigest ? 1 : 0.5,
                paddingInline: 8,
                ...textStyle(11, 15, MUTED, 500),
              }}
            >
              {isCopied
                ? webT("worktree.setupApproval.copied")
                : webT("worktree.setupApproval.copyDigest")}
            </button>
          </dd>
        </div>

        {isDigestMismatch ? (
          <div style={{ alignItems: "baseline", display: "flex", flexWrap: "wrap", gap: "4px 12px" }}>
            <dt style={{ ...textStyle(11, 16, FAINT, 500), minWidth: 116 }}>
              {webT("worktree.setupApproval.previousDigestLabel")}
            </dt>
            <dd style={{ margin: 0, minWidth: 0 }}>
              <code
                data-setup-script-previous-digest=""
                style={{
                  ...monoStyle(11, 16, MUTED),
                  overflowWrap: "anywhere",
                }}
              >
                {normalizedPrevious}
              </code>
            </dd>
          </div>
        ) : null}
      </dl>

      {scriptPreview !== null && scriptPreview !== undefined && scriptPreview.length > 0 ? (
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <div style={textStyle(11, 15, FAINT, 500)}>
            {webT("worktree.setupApproval.previewLabel")}
          </div>
          <pre
            data-setup-script-preview=""
            style={{
              ...monoStyle(11, 16, INK),
              backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
              borderRadius: 8,
              boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
              margin: 0,
              maxHeight: 160,
              overflow: "auto",
              paddingBlock: 8,
              paddingInline: 10,
              whiteSpace: "pre-wrap",
              wordBreak: "break-word",
            }}
          >
            {scriptPreview}
          </pre>
        </div>
      ) : null}

      {!isValidDigest ? (
        <div
          role="alert"
          data-setup-script-invalid-digest=""
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            borderRadius: 8,
            boxShadow: "var(--goat2-danger-border, #F2C9C9) 0px 0px 0px 1px inset",
            display: "flex",
            gap: 8,
            paddingBlock: 8,
            paddingInline: 10,
            ...textStyle(12, 16, DANGER_TEXT),
          }}
        >
          <span
            aria-hidden
            style={{
              backgroundColor: DANGER,
              borderRadius: 999,
              flexShrink: 0,
              height: 6,
              width: 6,
            }}
          />
          <span>{webT("worktree.setupApproval.invalidDigest")}</span>
        </div>
      ) : null}

      {error !== null && error.trim().length > 0 ? (
        <div
          role="alert"
          data-setup-script-error=""
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
            borderRadius: 8,
            boxShadow: "var(--goat2-danger-border, #F2C9C9) 0px 0px 0px 1px inset",
            display: "flex",
            gap: 8,
            paddingBlock: 8,
            paddingInline: 10,
            ...textStyle(12, 16, DANGER_TEXT),
          }}
        >
          <span
            aria-hidden
            style={{
              backgroundColor: DANGER,
              borderRadius: 999,
              flexShrink: 0,
              height: 6,
              width: 6,
            }}
          />
          <span><HostErrorText message={error} /></span>
        </div>
      ) : null}

      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8, justifyContent: "flex-end" }}>
        <button
          type="button"
          data-setup-script-deny=""
          disabled={busy}
          onClick={onDeny}
          className="transition-colors hover:bg-[var(--goat2-surface-muted,#F3F3F3)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#2F6FED)]"
          style={{
            alignItems: "center",
            backgroundColor: "var(--goat2-surface, #FFFFFF)",
            border: "none",
            borderRadius: 8,
            boxShadow: "var(--goat2-input-border, #DFDFDF) 0px 0px 0px 1px inset",
            boxSizing: "border-box",
            cursor: busy ? "default" : "pointer",
            display: "inline-flex",
            height: 32,
            justifyContent: "center",
            opacity: busy ? 0.55 : 1,
            paddingInline: 12,
            ...textStyle(12, 16, INK, 500),
          }}
        >
          {webT("worktree.setupApproval.deny")}
        </button>

        <button
          type="button"
          data-setup-script-approve=""
          disabled={busy || !isValidDigest}
          onClick={handleApproveClick}
          className="transition-opacity hover:opacity-90 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--goat2-focus-ring,#2F6FED)]"
          style={{
            alignItems: "center",
            backgroundColor: INK,
            border: "none",
            borderRadius: 8,
            boxSizing: "border-box",
            cursor: busy || !isValidDigest ? "default" : "pointer",
            display: "inline-flex",
            height: 32,
            justifyContent: "center",
            opacity: busy || !isValidDigest ? 0.55 : 1,
            paddingInline: 14,
            ...textStyle(12, 16, "var(--goat2-primary-ink, #FFFFFF)", 500),
          }}
        >
          {busy
            ? webT("worktree.setupApproval.approving")
            : isDigestMismatch
              ? webT("worktree.setupApproval.approveUpdated")
              : webT("worktree.setupApproval.approve")}
        </button>
      </div>
    </section>
  );
}
