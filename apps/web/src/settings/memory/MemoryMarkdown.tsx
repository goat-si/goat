// The rendered body of a memory file: Markdown with quiet date and source badges on facts.
import type { Element } from "hast";
import type { CSSProperties } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { useWebT, webT } from "../../i18n/index.ts";
import { remarkCjkEmphasis } from "../../lib/markdown/markdownCjkEmphasis.ts";
import { FAINT, INK, LINE, MUTED, text } from "../../providers/ui.tsx";
import { FACT_META_PROPERTIES, remarkMemoryMetadata } from "./memoryReaderModel.ts";

const REMARK_PLUGINS = [remarkGfm, remarkCjkEmphasis, remarkMemoryMetadata];

const FACT_STYLE: CSSProperties = {
  ...text(12, FAINT),
  display: "inline-block",
  marginLeft: 8,
  fontVariantNumeric: "tabular-nums",
  whiteSpace: "nowrap",
  verticalAlign: "bottom",
  maxWidth: "22ch",
  overflow: "hidden",
  textOverflow: "ellipsis",
};

function factProperty(node: Element | undefined, name: string): string | null {
  const value = node?.properties[name];
  return typeof value === "string" && value.length > 0 ? value : null;
}

function MemoryFactBadges({ node }: { readonly node: Element | undefined }) {
  const webT = useWebT();
  const observed = factProperty(node, FACT_META_PROPERTIES.observed);
  const source = factProperty(node, FACT_META_PROPERTIES.source);
  const superseded = factProperty(node, FACT_META_PROPERTIES.superseded);
  if (observed === null && source === null && superseded === null) return null;
  return (
    <span data-memory-fact-badges="" style={{ display: "inline" }}>
      {observed !== null ? (
        <span
          data-memory-fact-observed={observed}
          aria-label={webT("settings.memory.file.factObserved", { date: observed })}
          style={FACT_STYLE}
        >
          {observed}
        </span>
      ) : null}
      {superseded !== null ? (
        <span data-memory-fact-superseded={superseded} style={FACT_STYLE}>
          {webT("settings.memory.file.factSuperseded", { date: superseded })}
        </span>
      ) : null}
      {source !== null ? (
        <span
          data-memory-fact-source={source}
          aria-label={webT("settings.memory.file.factSource", { source })}
          style={FACT_STYLE}
        >
          {source}
        </span>
      ) : null}
    </span>
  );
}

const MARKDOWN_COMPONENTS: Components = {
  h1: ({ children }) => (
    <h1 style={{ ...text(18, INK, 600), lineHeight: 1.3, textWrap: "balance", margin: "0 0 12px" }}>{children}</h1>
  ),
  h2: ({ children }) => (
    <h2
      style={{
        ...text(15, INK, 600),
        lineHeight: 1.35,
        textWrap: "balance",
        margin: "18px 0 10px",
        paddingBottom: 6,
        borderBottom: `1px solid ${LINE}`,
      }}
    >
      {children}
    </h2>
  ),
  h3: ({ children }) => (
    <h3 style={{ ...text(14, INK, 600), lineHeight: 1.4, textWrap: "balance", margin: "14px 0 6px" }}>{children}</h3>
  ),
  p: ({ children }) => (
    <p style={{ ...text(13, INK), lineHeight: 1.55, maxWidth: "65ch", margin: "0 0 10px", overflowWrap: "anywhere" }}>
      {children}
    </p>
  ),
  // Lists keep block layout so their markers show (#5718); memoryStyles.css spaces them and sets the marker style.
  ul: ({ children, className }) => <ul className={className}>{children}</ul>,
  ol: ({ children, className, start }) => (
    <ol className={className} start={start}>
      {children}
    </ol>
  ),
  li: ({ children, className, node }) => (
    <li className={className} style={{ ...text(13, INK), lineHeight: 1.55, maxWidth: "65ch", overflowWrap: "anywhere" }}>
      {children}
      <MemoryFactBadges node={node} />
    </li>
  ),
  blockquote: ({ children }) => (
    <blockquote
      style={{
        margin: "0 0 12px",
        padding: "10px 12px",
        borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
        backgroundColor: "var(--goat2-surface-subtle)",
        border: "1px solid var(--goat2-border)",
        color: MUTED,
        lineHeight: 1.55,
        maxWidth: "65ch",
      }}
    >
      {children}
    </blockquote>
  ),
  code: ({ children, className }) => {
    const isBlock = typeof className === "string" && className.includes("language-");
    return (
      <code
        style={{
          fontFamily: "var(--font-mono, ui-monospace, SFMono-Regular, Menlo, monospace)",
          fontSize: 12,
          ...(isBlock
            ? { display: "block", whiteSpace: "pre-wrap", overflowWrap: "anywhere" }
            : {
                backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
                padding: "1px 5px",
                borderRadius: "max(1px, calc(var(--radius-mark) - 2px))",
              }),
        }}
      >
        {children}
      </code>
    );
  },
  pre: ({ children }) => (
    <pre
      style={{
        margin: "0 0 10px",
        padding: "10px 12px",
        borderRadius: "max(1px, calc(var(--radius-control) - 2px))",
        backgroundColor: "var(--surface-code-well)",
        overflowX: "auto",
      }}
    >
      {children}
    </pre>
  ),
  a: ({ children, href }) => (
    <a
      href={href}
      target="_blank"
      rel="noopener noreferrer"
      style={{ color: "var(--fg-link)", textDecoration: "underline" }}
    >
      {children}
    </a>
  ),
  img: ({ alt, src }) => {
    const label = alt?.trim() ? webT("settings.memory.image.alt", { alt: alt.trim() }) : webT("settings.memory.image.external");
    const safeHref = typeof src === "string" && /^https?:\/\//i.test(src) ? src : null;
    if (safeHref) {
      return (
        <a
          href={safeHref}
          target="_blank"
          rel="noopener noreferrer"
          data-memory-blocked-image=""
          style={{ color: MUTED, textDecoration: "underline" }}
        >
          [{label}]
        </a>
      );
    }
    return (
      <span data-memory-blocked-image="" style={{ color: MUTED }}>
        [{label}]
      </span>
    );
  },
  table: ({ children }) => (
    <div style={{ overflowX: "auto", margin: "0 0 10px" }}>
      <table style={{ width: "100%", borderCollapse: "collapse", ...text(12, INK) }}>{children}</table>
    </div>
  ),
  th: ({ children }) => (
    <th
      style={{
        textAlign: "left",
        padding: "6px 8px",
        borderBottom: "1px solid var(--goat2-border-strong, #DADADA)",
        fontWeight: 600,
      }}
    >
      {children}
    </th>
  ),
  td: ({ children }) => <td style={{ padding: "6px 8px", borderBottom: `1px solid ${LINE}` }}>{children}</td>,
};

export function MemoryMarkdown({ body }: { readonly body: string }) {
  return (
    <div data-memory-markdown-body="" style={{ minWidth: 0 }}>
      <Markdown remarkPlugins={REMARK_PLUGINS} components={MARKDOWN_COMPONENTS}>
        {body}
      </Markdown>
    </div>
  );
}
