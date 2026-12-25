// A kernel trace: one JSON object per line, written by crates/goat2-state-kernels/examples/emit_traces.
export type Value = boolean | number | string | readonly Value[];
export type Fields = Readonly<Record<string, Value>>;

export interface TraceEvent {
  readonly kernel: string;
  readonly step: number;
  readonly action: string;
  readonly args: Fields;
  readonly out: string;
  readonly post: Fields;
}

/** One step: the settings of the init line, the state before it and the event itself. */
export interface Transition {
  readonly config: Fields;
  readonly prev: Fields;
  readonly event: TraceEvent;
}

export interface Expected {
  readonly out: string;
  readonly post: Fields;
}

/**
 * The rules of one kernel, written from the rules and not from the Rust code. The invariant names are the names in the
 * kernel's TLA+ model.
 */
export interface KernelRules {
  readonly model: string;
  initial(config: Fields): Fields;
  /** The only allowed answer and next state; undefined for an action the kernel does not have in this state. */
  step(t: Transition): Expected | undefined;
  readonly invariants: Readonly<Record<string, (t: Transition) => boolean>>;
}

/** The trace is not readable as a trace. This is never reported as a broken invariant. */
export class TraceFormatError extends Error {}

function field(from: Fields, key: string): Value {
  const value = from[key];
  if (value === undefined) throw new TraceFormatError(`missing field ${key}`);
  return value;
}

export function num(from: Fields, key: string): number {
  const value = field(from, key);
  if (typeof value !== "number") throw new TraceFormatError(`${key} is not a number`);
  return value;
}

export function str(from: Fields, key: string): string {
  const value = field(from, key);
  if (typeof value !== "string") throw new TraceFormatError(`${key} is not a string`);
  return value;
}

export function bool(from: Fields, key: string): boolean {
  const value = field(from, key);
  if (typeof value !== "boolean") throw new TraceFormatError(`${key} is not a boolean`);
  return value;
}

export function nums(from: Fields, key: string): readonly number[] {
  const value = field(from, key);
  if (!Array.isArray(value)) throw new TraceFormatError(`${key} is not a list`);
  return value.map((item: Value) => {
    if (typeof item !== "number") throw new TraceFormatError(`${key} holds something other than numbers`);
    return item;
  });
}

/** Text that is equal exactly when two values are, whatever the order of their keys. */
export function canonical(value: Value | Fields): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (typeof value !== "object") return JSON.stringify(value);
  const entries = Object.entries(value as Fields).sort(([a], [b]) => (a < b ? -1 : 1));
  return `{${entries.map(([key, item]) => `${JSON.stringify(key)}:${canonical(item)}`).join(",")}}`;
}
