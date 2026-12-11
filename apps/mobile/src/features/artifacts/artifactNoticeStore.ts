type Listener = () => void;
let notice: string | null = null;
const listeners = new Set<Listener>();
export const getArtifactNotice = () => notice;
export function subscribeArtifactNotice(listener: Listener) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
export function setArtifactNotice(message: string | null) {
  notice = message;
  for (const listener of listeners) listener();
}
