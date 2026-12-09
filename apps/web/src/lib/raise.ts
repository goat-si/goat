/**
 * Throws `error`. A component or hook that must fail inside a `try` block calls this instead of a `throw` statement:
 * React Compiler cannot lower a `throw` statement inside `try/catch` and leaves the whole function uncompiled, while a
 * call that throws compiles and reaches the same `catch` with the same value.
 */
export function raise(error: unknown): never {
  throw error;
}
