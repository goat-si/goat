import { useWebT } from "../i18n/index.ts";
import { Button, ErrorLine, FAINT, INK, LINE, MUTED, text } from "../providers/ui.tsx";
import { slackLinkCommand } from "./slackManifest.ts";
import type { SlackAuthMode, SlackLinkCodeResult, SlackLinkedUser } from "./slackSettingsModel.ts";
import { LinkCommandCopy, withNode } from "./SlackSetupParts.tsx";
import {
  BORDER,
  BORDER_STRONG,
  DANGER,
  DANGER_BORDER,
  MONO,
  SURFACE,
  boxStyle,
  cardStyle,
  codeChipStyle,
  colGap,
  pillStyle,
  rowBetween,
  rowCenter,
} from "./slackSettingsStyles.ts";

export interface SlackAccountLinkingPanelProps {
  readonly authMode: SlackAuthMode;
  readonly hasConnection: boolean;
  readonly busy: boolean;
  readonly linkedUsers: ReadonlyArray<SlackLinkedUser>;
  readonly linkCode: SlackLinkCodeResult | null;
  readonly generatingLinkCode: boolean;
  readonly linkCodeError: string | null;
  readonly unlinkingUserId: string | null;
  readonly unlinkError: string | null;
  readonly canGenerateLinkCode: boolean;
  readonly canUnlinkUser: boolean;
  readonly onGenerateLinkCode: () => void;
  readonly onUnlinkUser: (slackUserId: string) => void;
}

export function AccountLinkingPanel(p: SlackAccountLinkingPanelProps) {
  const t = useWebT();
  const linkingBusy = p.generatingLinkCode || p.unlinkingUserId !== null;
  const generateDisabled = !p.hasConnection || p.busy || linkingBusy || !p.canGenerateLinkCode;
  return (
    <div data-slack-account-linking="" style={{ ...cardStyle, marginTop: 4, borderColor: p.authMode === "linked" ? BORDER_STRONG : BORDER }}>
      <div style={rowBetween}>
        <div style={colGap(2)}>
          <div style={rowCenter}>
            <span style={text(13, INK, 600)}>{t("settings.slack.linking.title")}</span>
            <span data-slack-linked-count="" style={{ ...pillStyle("subtle"), fontVariantNumeric: "tabular-nums" }}>
              {t(p.linkedUsers.length === 1 ? "settings.slack.linking.countOne" : "settings.slack.linking.countOther", { count: p.linkedUsers.length })}
            </span>
          </div>
          <div style={text(12, MUTED)}>
            {p.authMode === "linked"
              ? t("settings.slack.linking.linkedPolicy")
              : t("settings.slack.linking.workspacePolicy")}
          </div>
        </div>
        <Button onClick={p.onGenerateLinkCode} disabled={generateDisabled} label={t("settings.slack.linking.generateAria")}>
          {p.generatingLinkCode ? t("settings.slack.linking.generating") : t("settings.slack.linking.generate")}
        </Button>
      </div>

      {p.linkCode ? (
        <div role="status" data-slack-link-code="" style={{ ...boxStyle(BORDER_STRONG), ...colGap(6) }}>
          <div style={rowBetween}>
            <span style={text(12, INK, 500)}>{t("settings.slack.linking.codeTitle")}</span>
            <span style={{ ...text(12, MUTED), fontVariantNumeric: "tabular-nums" }}>{t("settings.slack.linking.expires", { time: p.linkCode.expiresAt })}</span>
          </div>
          <div style={rowCenter}>
            <code data-slack-link-code-value="" style={{ ...codeChipStyle, fontSize: 14, fontWeight: 600, letterSpacing: "0.04em", padding: "4px 8px" }}>
              {p.linkCode.code}
            </code>
            <span style={text(12, MUTED)}>
              {withNode(
                t("settings.slack.linking.dmCommand"),
                "command",
                <code data-slack-link-dm-command="" style={codeChipStyle}>{`link ${p.linkCode.code}`}</code>,
              )}
            </span>
          </div>
          <LinkCommandCopy command={slackLinkCommand(p.linkCode.code)} />
        </div>
      ) : null}

      {p.linkCodeError ? (
        <div role="alert" data-slack-link-code-error="" style={{ ...rowBetween, ...boxStyle(DANGER_BORDER) }}>
          <span style={text(12, DANGER)}>{p.linkCodeError}</span>
          <Button onClick={p.onGenerateLinkCode} disabled={generateDisabled} label={t("settings.slack.linking.retryAria")}>{t("settings.slack.linking.retry")}</Button>
        </div>
      ) : null}

      <ErrorLine error={p.unlinkError} />

      {p.linkedUsers.length > 0 ? (
        <div role="list" aria-label={t("settings.slack.linking.title")} data-slack-linked-users="" style={{ borderRadius: "max(1px, calc(var(--radius-control) - 2px))", backgroundColor: "var(--surface-code-well)", overflow: "hidden" }}>
          {p.linkedUsers.map((user, index) => (
            <div
              key={user.slackUserId}
              role="listitem"
              data-linked-slack-user={user.slackUserId}
              style={{ ...rowBetween, padding: "8px 12px", borderBottom: index < p.linkedUsers.length - 1 ? `1px solid ${LINE}` : undefined }}
            >
              <div style={{ ...colGap(2), minWidth: 0 }}>
                <div style={rowCenter}>
                  {user.displayName ? <span style={text(13, INK, 500)}>{user.displayName}</span> : null}
                  <span style={{ ...text(12, user.displayName ? MUTED : INK, 500), fontFamily: MONO }}>{user.slackUserId}</span>
                </div>
                <div style={text(12, MUTED)}>
                  {withNode(
                    user.linkedAt
                      ? t("settings.slack.linking.goatAccountLinkedAt", { time: user.linkedAt })
                      : t("settings.slack.linking.goatAccount"),
                    "account",
                    <span style={{ fontFamily: MONO, color: INK }}>{user.goatAccountId}</span>,
                  )}
                </div>
              </div>
              {p.canUnlinkUser ? (
                <Button
                  danger
                  onClick={() => p.onUnlinkUser(user.slackUserId)}
                  disabled={!p.hasConnection || p.busy || linkingBusy}
                  label={t("settings.slack.linking.unlinkAria", { id: user.slackUserId })}
                >
                  {p.unlinkingUserId === user.slackUserId ? t("settings.slack.linking.unlinking") : t("settings.slack.linking.unlink")}
                </Button>
              ) : null}
            </div>
          ))}
        </div>
      ) : (
        <div data-slack-linked-empty="" style={text(12, FAINT)}>
          {withNode(t("settings.slack.linking.empty"), "command", <code style={codeChipStyle}>{"link <CODE>"}</code>)}
        </div>
      )}
    </div>
  );
}
