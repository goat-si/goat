export function remoteActionDetail(label: string, machine: { readonly name: string }): string {
  return `${label} on ${machine.name} isn't available yet · Local threads only for now`;
}
