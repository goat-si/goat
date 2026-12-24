import { Fragment, type ReactNode } from "react";

/**
 * A translated sentence with an element in it: the {name} placeholders of `template` become `nodes[name]`, wherever the
 * language puts them. Pass t(key) without the variables the nodes fill:
 *   webRich(t("palette.newThreadInProject"), { project: <b>{title}</b> })
 */
export function webRich(template: string, nodes: Readonly<Record<string, ReactNode>>): ReactNode {
  return template.split(/(\{[A-Za-z0-9_]+\})/u).map((part, index) => {
    const name = /^\{(.+)\}$/u.exec(part)?.[1];
    return <Fragment key={index}>{name !== undefined && Object.hasOwn(nodes, name) ? nodes[name] : part}</Fragment>;
  });
}
