// Built-in Help & Capabilities Dialog: plain-language offline guides in all 9 locales plus live
// host bundled docs (`GET /help/docs`), searchable topics, and direct deep-link actions to
// Settings › Machines, Global Instructions, Bots & Channels, and Report a Problem.
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../i18n/groups/help.ts";
import { useRef, useState, useSyncExternalStore } from "react";
import { fetchBundledHelpDocs, type BundledHelpDoc } from "@goat2/client";
import {
  BookOpenIcon,
  BotIcon,
  BrainIcon,
  BugIcon,
  LaptopIcon,
  SearchIcon,
  XIcon,
  type HelpIconComponent as IconComponent,
} from "./helpIcons.tsx";
import { hostAuthToken, hostHttpBase } from "../host/hostHttpBase.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import type { SettingsPagePath } from "../settings/settingsSearch.ts";
import { isImeComposingEvent } from "../ui-state/ime.ts";
import {
  closeHelpDialogs,
  openReportProblem,
  selectHelpTopic,
  type HelpTopicId,
} from "./helpDialogsStore.ts";

interface TopicSpec {
  readonly id: HelpTopicId;
  readonly bundledPath: string | null;
  readonly icon: IconComponent;
  readonly titleKey: WebTranslationKey;
  readonly summaryKey: WebTranslationKey;
  readonly stepsKeys: ReadonlyArray<WebTranslationKey>;
  readonly tipKey: WebTranslationKey;
  readonly actionLabelKey: WebTranslationKey;
  readonly actionTarget:
    | { readonly kind: "settings"; readonly path: SettingsPagePath; readonly hash?: string }
    | { readonly kind: "report" };
}

const CAPABILITIES_TOPIC: TopicSpec = {
  id: "capabilities",
  bundledPath: null,
  icon: BookOpenIcon,
  titleKey: "help.docs.topic.capabilities.title",
  summaryKey: "help.docs.topic.capabilities.summary",
  stepsKeys: [
    "help.docs.topic.capabilities.step1",
    "help.docs.topic.capabilities.step2",
    "help.docs.topic.capabilities.step3",
    "help.docs.topic.capabilities.step4",
  ],
  tipKey: "help.docs.topic.capabilities.tip",
  actionLabelKey: "help.docs.topic.capabilities.action",
  actionTarget: { kind: "settings", path: "/settings/general", hash: "global-instructions" },
};

const TOPICS: ReadonlyArray<TopicSpec> = [
  CAPABILITIES_TOPIC,
  {
    id: "connecting-computers",
    bundledPath: "bundled/connecting-computers.md",
    icon: LaptopIcon,
    titleKey: "help.docs.topic.connect.title",
    summaryKey: "help.docs.topic.connect.summary",
    stepsKeys: [
      "help.docs.topic.connect.step1",
      "help.docs.topic.connect.step2",
      "help.docs.topic.connect.step3",
      "help.docs.topic.connect.step4",
    ],
    tipKey: "help.docs.topic.connect.tip",
    actionLabelKey: "help.docs.topic.connect.action",
    actionTarget: { kind: "settings", path: "/settings/machines" },
  },
  {
    id: "bots-and-threads",
    bundledPath: "bundled/bots-and-threads.md",
    icon: BotIcon,
    titleKey: "help.docs.topic.bots.title",
    summaryKey: "help.docs.topic.bots.summary",
    stepsKeys: [
      "help.docs.topic.bots.step1",
      "help.docs.topic.bots.step2",
      "help.docs.topic.bots.step3",
    ],
    tipKey: "help.docs.topic.bots.tip",
    actionLabelKey: "help.docs.topic.bots.action",
    actionTarget: { kind: "settings", path: "/settings/bots-channels" },
  },
  {
    id: "global-instructions",
    bundledPath: "bundled/global-instructions.md",
    icon: BrainIcon,
    titleKey: "help.docs.topic.globalRules.title",
    summaryKey: "help.docs.topic.globalRules.summary",
    stepsKeys: [
      "help.docs.topic.globalRules.step1",
      "help.docs.topic.globalRules.step2",
      "help.docs.topic.globalRules.step3",
    ],
    tipKey: "help.docs.topic.globalRules.tip",
    actionLabelKey: "help.docs.topic.globalRules.action",
    actionTarget: { kind: "settings", path: "/settings/general", hash: "global-instructions" },
  },
  {
    id: "reporting-problems",
    bundledPath: "bundled/reporting-problems.md",
    icon: BugIcon,
    titleKey: "help.docs.topic.report.title",
    summaryKey: "help.docs.topic.report.summary",
    stepsKeys: [
      "help.docs.topic.report.step1",
      "help.docs.topic.report.step2",
      "help.docs.topic.report.step3",
    ],
    tipKey: "help.docs.topic.report.tip",
    actionLabelKey: "help.docs.topic.report.action",
    actionTarget: { kind: "report" },
  },
];

interface BundledDocsCache {
  fetched: boolean;
  docs: ReadonlyArray<BundledHelpDoc>;
  readonly listeners: Set<() => void>;
}

const docsCache: BundledDocsCache = {
  fetched: false,
  docs: [],
  listeners: new Set(),
};

function subscribeBundledDocs(cb: () => void): () => void {
  docsCache.listeners.add(cb);
  if (!docsCache.fetched) {
    docsCache.fetched = true;
    const base = hostHttpBase();
    const token = hostAuthToken();
    if (base && token) {
      void fetchBundledHelpDocs(base, token, (url, init) => fetch(url, init)).then((loaded) => {
        if (loaded && loaded.length > 0) {
          docsCache.docs = loaded;
          for (const l of [...docsCache.listeners]) l();
        }
      });
    }
  }
  return () => {
    docsCache.listeners.delete(cb);
  };
}

function readBundledDocs(): ReadonlyArray<BundledHelpDoc> {
  return docsCache.docs;
}

export interface HelpDocsDialogProps {
  readonly open: boolean;
  readonly topic: HelpTopicId;
  readonly onOpenSettings: (path: SettingsPagePath, hash?: string) => void;
}

export function HelpDocsDialog({ open, topic, onOpenSettings }: HelpDocsDialogProps) {
  const tr = useWebT();
  const [query, setQuery] = useState("");
  const [showFullGuide, setShowFullGuide] = useState(false);
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const hostDocs = useSyncExternalStore(
    open ? subscribeBundledDocs : () => () => {},
    readBundledDocs,
    readBundledDocs,
  );

  if (!open) return null;

  const q = query.trim().toLowerCase();
  const visibleTopics = q
    ? TOPICS.filter((item) => {
        const hay = [
          tr(item.titleKey),
          tr(item.summaryKey),
          ...item.stepsKeys.map((k) => tr(k)),
          tr(item.tipKey),
        ]
          .join(" ")
          .toLowerCase();
        return hay.includes(q);
      })
    : TOPICS;

  const activeSpec =
    visibleTopics.find((t) => t.id === topic) ?? visibleTopics[0] ?? CAPABILITIES_TOPIC;
  const matchedHostDoc = activeSpec.bundledPath
    ? hostDocs.find((d) => d.path === activeSpec.bundledPath) ?? null
    : null;

  const handleAction = () => {
    const target = activeSpec.actionTarget;
    if (target.kind === "report") {
      openReportProblem();
      return;
    }
    closeHelpDialogs();
    onOpenSettings(target.path, target.hash);
  };

  return (
    <div
      data-help-docs-dialog=""
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 55,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        backgroundColor: "rgba(0, 0, 0, 0.36)",
        padding: 16,
      }}
      onClick={(e) => {
        if (e.target === e.currentTarget) closeHelpDialogs();
      }}
      onKeyDown={(e) => {
        if (isImeComposingEvent(e)) return;
        if (e.key === "Escape") closeHelpDialogs();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={tr("help.docs.dialogTitle")}
        style={{
          width: 760,
          maxWidth: "calc(100vw - 32px)",
          maxHeight: "calc(100vh - 48px)",
          display: "flex",
          flexDirection: "column",
          borderRadius: 16,
          backgroundColor: "var(--surface-popover)",
          border: "1px solid var(--border-bevel-inner)",
          boxShadow: "0 20px 60px rgba(0, 0, 0, 0.24)",
          overflow: "hidden",
          color: "var(--fg-primary)",
        }}
      >
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            padding: "16px 20px",
            borderBottom: "1px solid var(--border-subtle)",
            flexShrink: 0,
          }}
        >
          <div style={{ display: "flex", alignItems: "center", gap: 10, minWidth: 0 }}>
            <BookOpenIcon style={{ width: 18, height: 18, color: "var(--fg-muted)", flexShrink: 0 }} />
            <div style={{ minWidth: 0 }}>
              <h2 style={{ margin: 0, fontSize: 15, fontWeight: 600, lineHeight: "20px", color: "var(--fg-primary)" }}>
                {tr("help.docs.dialogTitle")}
              </h2>
              <p style={{ margin: 0, fontSize: 12, lineHeight: "16px", color: "var(--fg-muted)" }}>
                {tr("help.docs.dialogSubtitle")}
              </p>
            </div>
          </div>
          <button
            type="button"
            data-help-docs-close=""
            aria-label={tr("help.common.close")}
            onClick={closeHelpDialogs}
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              width: 28,
              height: 28,
              borderRadius: 8,
              border: "none",
              background: "transparent",
              color: "var(--fg-muted)",
              cursor: "pointer",
            }}
          >
            <XIcon style={{ width: 16, height: 16 }} />
          </button>
        </div>

        <div
          style={{
            padding: "10px 20px",
            borderBottom: "1px solid var(--border-subtle)",
            display: "flex",
            alignItems: "center",
            gap: 8,
            flexShrink: 0,
          }}
        >
          <SearchIcon style={{ width: 15, height: 15, color: "var(--fg-muted)", flexShrink: 0 }} />
          <input
            ref={searchInputRef}
            type="text"
            data-help-docs-search=""
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={tr("help.docs.searchPlaceholder")}
            aria-label={tr("help.docs.searchPlaceholder")}
            style={{
              flex: 1,
              minWidth: 0,
              border: "none",
              outline: "none",
              background: "transparent",
              color: "var(--fg-primary)",
              fontSize: 13,
              lineHeight: "20px",
            }}
          />
          {query.length > 0 ? (
            <button
              type="button"
              data-help-docs-clear-search=""
              aria-label={tr("help.common.close")}
              onClick={() => {
                setQuery("");
                searchInputRef.current?.focus();
              }}
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "center",
                width: 22,
                height: 22,
                borderRadius: 6,
                border: "none",
                background: "transparent",
                color: "var(--fg-muted)",
                cursor: "pointer",
                flexShrink: 0,
              }}
            >
              <XIcon style={{ width: 14, height: 14 }} />
            </button>
          ) : null}
        </div>

        <div
          style={{
            display: "flex",
            flex: 1,
            minHeight: 0,
            overflow: "hidden",
          }}
        >
          <nav
            aria-label={tr("help.docs.topicsAria")}
            style={{
              width: 224,
              flexShrink: 0,
              minHeight: 0,
              borderRight: "1px solid var(--border-subtle)",
              padding: 10,
              overflowY: "auto",
              display: "flex",
              flexDirection: "column",
              gap: 2,
            }}
          >
            {visibleTopics.length === 0 ? (
              <p style={{ margin: "8px 10px", fontSize: 12.5, color: "var(--fg-muted)" }}>
                {tr("help.docs.noMatches")}
              </p>
            ) : (
              visibleTopics.map((item) => {
                const Icon = item.icon;
                const active = item.id === activeSpec.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    data-help-topic={item.id}
                    aria-current={active ? "page" : undefined}
                    onClick={() => {
                      selectHelpTopic(item.id);
                      setShowFullGuide(false);
                    }}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 8,
                      width: "100%",
                      textAlign: "left",
                      padding: "8px 10px",
                      borderRadius: 8,
                      border: active
                        ? "1px solid var(--border-bevel-inner)"
                        : "1px solid transparent",
                      backgroundColor: active ? "var(--surface-row-selected)" : "transparent",
                      color: active ? "var(--fg-primary)" : "var(--fg-secondary)",
                      fontSize: 13,
                      fontWeight: active ? 500 : 400,
                      cursor: "pointer",
                    }}
                  >
                    <Icon style={{ width: 15, height: 15, flexShrink: 0, color: "var(--fg-muted)" }} />
                    <span style={{ minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {tr(item.titleKey)}
                    </span>
                  </button>
                );
              })
            )}
          </nav>

          <div
            data-help-docs-body=""
            style={{
              flex: 1,
              minWidth: 0,
              minHeight: 0,
              padding: "18px 22px",
              overflowY: "auto",
              display: "flex",
              flexDirection: "column",
              gap: 14,
            }}
          >
            <div>
              <h3 style={{ margin: "0 0 6px", fontSize: 16, fontWeight: 600, color: "var(--fg-primary)" }}>
                {tr(activeSpec.titleKey)}
              </h3>
              <p style={{ margin: 0, fontSize: 13.5, lineHeight: "20px", color: "var(--fg-secondary)" }}>
                {tr(activeSpec.summaryKey)}
              </p>
            </div>

            <ol
              style={{
                margin: 0,
                paddingLeft: 20,
                display: "flex",
                flexDirection: "column",
                gap: 8,
                fontSize: 13.5,
                lineHeight: "20px",
                color: "var(--fg-primary)",
              }}
            >
              {activeSpec.stepsKeys.map((stepKey) => (
                <li key={stepKey}>{tr(stepKey)}</li>
              ))}
            </ol>

            <div
              style={{
                padding: "10px 12px",
                borderRadius: 10,
                backgroundColor: "var(--surface-code-well)",
                border: "1px solid var(--border-subtle)",
                fontSize: 12.5,
                lineHeight: "18px",
                color: "var(--fg-secondary)",
              }}
            >
              {tr(activeSpec.tipKey)}
            </div>

            {matchedHostDoc ? (
              <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                <button
                  type="button"
                  data-help-docs-toggle-source=""
                  onClick={() => setShowFullGuide((prev) => !prev)}
                  style={{
                    alignSelf: "flex-start",
                    padding: "4px 10px",
                    borderRadius: 6,
                    border: "1px solid var(--border-bevel-inner)",
                    backgroundColor: "transparent",
                    color: "var(--fg-secondary)",
                    fontSize: 12,
                    cursor: "pointer",
                  }}
                >
                  {showFullGuide ? tr("help.docs.hideReference") : tr("help.docs.showReference")}
                </button>
                {showFullGuide ? (
                  <pre
                    data-help-docs-source=""
                    style={{
                      margin: 0,
                      padding: 12,
                      borderRadius: 10,
                      backgroundColor: "var(--surface-code-well)",
                      border: "1px solid var(--border-subtle)",
                      fontFamily: "var(--font-mono)",
                      fontSize: 12,
                      lineHeight: "18px",
                      whiteSpace: "pre-wrap",
                      color: "var(--fg-secondary)",
                    }}
                  >
                    {matchedHostDoc.content}
                  </pre>
                ) : null}
              </div>
            ) : null}
          </div>
        </div>

        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            padding: "12px 20px",
            borderTop: "1px solid var(--border-subtle)",
            flexShrink: 0,
          }}
        >
          <button
            type="button"
            data-help-docs-open-report=""
            onClick={openReportProblem}
            style={{
              display: "inline-flex",
              alignItems: "center",
              gap: 6,
              height: 32,
              paddingInline: 12,
              borderRadius: 8,
              border: "1px solid var(--border-bevel-inner)",
              backgroundColor: "transparent",
              color: "var(--fg-primary)",
              fontSize: 13,
              cursor: "pointer",
            }}
          >
            <BugIcon style={{ width: 14, height: 14 }} />
            <span>{tr("help.report.openButton")}</span>
          </button>

          <button
            type="button"
            data-help-docs-primary-action=""
            onClick={handleAction}
            style={{
              height: 32,
              paddingInline: 14,
              borderRadius: 8,
              border: "1px solid var(--fg-primary)",
              backgroundColor: "var(--fg-primary)",
              color: "var(--fg-on-primary)",
              fontSize: 13,
              fontWeight: 500,
              cursor: "pointer",
            }}
          >
            {tr(activeSpec.actionLabelKey)}
          </button>
        </div>
      </div>
    </div>
  );
}
