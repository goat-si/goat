export function subscribeToSet<T>(listeners: Set<T>) {
  return (listener: T): (() => void) => {
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  };
}
