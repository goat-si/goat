import { mergeProps } from "@base-ui/react/merge-props";
import { useRender } from "@base-ui/react/use-render";
import { cva, type VariantProps } from "class-variance-authority";
import type * as React from "react";

import { cn } from "~/lib/utils";

const contextChipVariants = cva(
  "inline-flex max-w-full font-medium [&_svg]:block [&_svg]:shrink-0 [&_svg]:self-center [button&,a&,[data-popup-open]&]:cursor-pointer focus-visible:outline-2 focus-visible:outline-foreground disabled:cursor-default",
  {
    defaultVariants: { kind: "neutral", appearance: "pill" },
    variants: {
      appearance: {
        pill: "h-[1.41em] items-center gap-[0.33em] rounded-[max(0px,calc(0.5em+var(--radius-mark)-6px))] border px-[0.5em] align-middle text-[0.86em] leading-none [&_svg]:size-[1.17em] [button&,a&]:transition-colors [button&,a&]:motion-reduce:transition-none focus-visible:-outline-offset-2",
        // A reference reads as a link inside the sentence: the text's own size and
        // baseline, the link color, and an underline only where it does something.
        // The label sets the baseline; the icon centers on the label's line.
        link: "items-baseline gap-1 rounded-xs px-0.5 align-baseline text-info-foreground no-underline decoration-dashed underline-offset-2 [&_svg]:size-[1em] [button:enabled&,a&]:hover:underline focus-visible:outline-1 focus-visible:-outline-offset-1",
      },
      kind: {
        neutral: "border-border/70 bg-accent/40 text-foreground",
        image: "[--context-chip-accent:oklch(0.62_0.16_16)]",
        video: "[--context-chip-accent:oklch(0.62_0.16_48)]",
        file: "[--context-chip-accent:oklch(0.62_0.136_237)]",
        mention: "[--context-chip-accent:oklch(0.62_0.11_215)]",
        terminal: "[--context-chip-accent:oklch(0.62_0.134_163)]",
        element: "[--context-chip-accent:oklch(0.62_0.134_70)]",
        "preview-annotation": "[--context-chip-accent:oklch(0.62_0.134_70)]",
        "review-comment": "[--context-chip-accent:oklch(0.62_0.16_292)]",
        "pull-request": "[--context-chip-accent:oklch(0.62_0.16_277)]",
        "pr-open": "[--context-chip-accent:oklch(0.62_0.134_163)]",
        "pr-draft": "[--context-chip-accent:oklch(0.62_0.02_259)]",
        "pr-merged": "[--context-chip-accent:oklch(0.62_0.16_292)]",
        "pr-closed": "[--context-chip-accent:oklch(0.62_0.16_16)]",
        skill: "[--context-chip-accent:oklch(0.62_0.16_322)]",
        thread:
          "h-[1.4em] max-w-[min(24rem,100%)] rounded-md border-[var(--border-bevel-inner,var(--border))] bg-[var(--surface-code-well,var(--muted))] px-[0.42em] gap-[0.3em] align-[-0.14em] text-[0.88em] font-medium leading-none text-foreground transition-[background-color,border-color,color] duration-[90ms] ease-out hover:duration-0 [&_svg]:size-[1em] [&_svg]:text-muted-foreground [button:enabled&,a&]:hover:border-[var(--border-strong,var(--border))] [button:enabled&,a&]:hover:bg-[var(--surface-row-hover,var(--accent))] [button:enabled&,a&]:hover:[&_svg]:text-foreground",
        capability: "[--context-chip-accent:oklch(0.62_0.15_145)]",
        citation: "[--context-chip-accent:oklch(0.62_0.16_259)]",
      },
      state: {
        unresolved: "border-dashed",
        invalid: "",
        unavailable: "",
      },
    },
    compoundVariants: [
      {
        appearance: "pill",
        kind: [
          "image",
          "video",
          "file",
          "terminal",
          "element",
          "preview-annotation",
          "review-comment",
          "pull-request",
          "pr-open",
          "pr-draft",
          "pr-merged",
          "pr-closed",
          "citation",
        ],
        className:
          "[--context-chip-border:color-mix(in_oklab,var(--context-chip-accent)_34%,var(--contrast-border))] [--context-chip-border-hover:color-mix(in_oklab,var(--context-chip-accent)_48%,var(--contrast-border))] [--context-chip-foreground:color-mix(in_oklab,var(--context-chip-accent)_22%,var(--contrast-foreground))] border-(--context-chip-border) bg-(--context-chip-accent)/11 text-(--context-chip-foreground) [button:enabled&,a&]:hover:border-(--context-chip-border-hover) [button:enabled&,a&]:hover:bg-(--context-chip-accent)/17",
      },
      { appearance: "pill", state: "unresolved", className: "text-foreground" },
      { appearance: "link", state: "unresolved", className: "text-muted-foreground" },
      {
        appearance: "pill",
        state: "invalid",
        className: "border-destructive/35 bg-destructive/8 text-destructive",
      },
      { appearance: "link", state: "invalid", className: "text-destructive-foreground" },
      {
        appearance: "pill",
        state: "unavailable",
        className:
          "border-border/70 bg-muted text-muted-foreground [button:enabled&,a&]:hover:border-border [button:enabled&,a&]:hover:bg-muted/80",
      },
      { appearance: "link", state: "unavailable", className: "text-muted-foreground" },
    ],
  },
);

type ContextChipKind = NonNullable<VariantProps<typeof contextChipVariants>["kind"]>;

/** Named references (a skill, a capability, a file mention) read as links in the text;
 *  thread references and attached/quoted context render as inline pills (INLINE-THREAD-REF-01). */
const LINK_KINDS: ReadonlySet<ContextChipKind> = new Set([
  "skill",
  "capability",
  "mention",
]);

interface ContextChipProps extends useRender.ComponentProps<"span"> {
  kind?: ContextChipKind;
  state?: "unresolved" | "invalid" | "unavailable";
}

function ContextChip({ className, kind, state, render, ...props }: ContextChipProps) {
  const appearance = kind && LINK_KINDS.has(kind) ? "link" : "pill";
  const defaultProps = {
    className: cn(contextChipVariants({ appearance, kind, state }), className),
    "data-slot": "context-chip",
    // Wrappers such as tooltip triggers replace data-slot, so styling keys on this.
    "data-context-chip-appearance": appearance,
    "data-state": state,
  };
  return useRender({
    defaultTagName: "span",
    props: mergeProps<"span">(defaultProps, props),
    render,
  });
}

function ContextChipLabel({ className, ...props }: React.ComponentProps<"span">) {
  return (
    <span
      className={cn("block min-w-0 truncate leading-tight", className)}
      data-slot="context-chip-label"
      {...props}
    />
  );
}

function ContextChipAction({ className, render, ...props }: useRender.ComponentProps<"button">) {
  const defaultProps = {
    className: cn(
      "ml-[0.17em] inline-flex size-[1.17em] shrink-0 cursor-pointer items-center justify-center rounded-sm text-current transition-colors hover:bg-(--context-chip-accent,var(--color-foreground))/17 focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-ring motion-reduce:transition-none [&_svg]:size-[0.85em]",
      className,
    ),
    "data-slot": "context-chip-action",
    type: render ? undefined : ("button" as const),
  };
  return useRender({
    defaultTagName: "button",
    props: mergeProps<"button">(defaultProps, props),
    render,
  });
}

export { ContextChip, ContextChipAction, ContextChipLabel, type ContextChipKind };
