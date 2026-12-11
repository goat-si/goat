// React Native as plain DOM for terminal and sheet tests: View, Pressable, ScrollView and Text render through react-dom.
import { useImperativeHandle, type ReactNode, type Ref } from "react";

type AnyProps = Record<string, unknown> & { readonly children?: ReactNode };

export const layoutCallbacks: Array<(event: { nativeEvent: { layout: { width: number; height: number } } }) => void> = [];

function domProps(props: AnyProps) {
  const style = (props.style ?? {}) as Record<string, unknown>;
  const state = props.accessibilityState as
    | { selected?: boolean; checked?: boolean | "mixed"; expanded?: boolean }
    | undefined;
  return {
    "data-testid": props.testID as string | undefined,
    "data-display": style.display === "none" ? "none" : "flex",
    "data-left": style.left === undefined ? undefined : String(style.left),
    "data-width": style.width === undefined ? undefined : String(style.width),
    role: props.accessibilityRole as string | undefined,
    "aria-label": props.accessibilityLabel as string | undefined,
    "aria-selected": state?.selected,
    "aria-checked": state?.checked,
    "aria-expanded": state?.expanded,
    "aria-hidden": props.accessibilityElementsHidden === true ? true : undefined,
  };
}

export function View(props: AnyProps & { readonly ref?: Ref<unknown> }) {
  const { ref, onLayout, ...rest } = props;
  useImperativeHandle(ref, () => ({ measureInWindow: (cb: (x: number) => void) => cb(0) }));
  if (typeof onLayout === "function") layoutCallbacks.push(onLayout as (typeof layoutCallbacks)[number]);
  return <div {...domProps(rest)}>{rest.children}</div>;
}

export function ScrollView(props: AnyProps) {
  return <div {...domProps(props)}>{props.children}</div>;
}

export function Pressable(props: AnyProps) {
  const style = typeof props.style === "function" ? (props.style as (s: { pressed: boolean }) => unknown)({ pressed: false }) : props.style;
  return (
    <button
      type="button"
      {...domProps({ ...props, style: style as AnyProps })}
      disabled={props.disabled === true ? true : undefined}
      onClick={props.onPress as () => void}
      onDoubleClick={props.onLongPress as () => void}
    >
      {props.children}
    </button>
  );
}

export function Text(props: AnyProps) {
  return <span data-testid={props.testID as string | undefined}>{props.children}</span>;
}

export const gtStub = (source: string, options?: Readonly<Record<string, unknown>>) =>
  source.replace(/\{(\w+)\}/g, (_match, name: string) => String(options?.[name] ?? ""));
