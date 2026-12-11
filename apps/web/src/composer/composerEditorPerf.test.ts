// @vitest-environment jsdom
import { Schema } from '@tiptap/pm/model';
import { EditorState } from '@tiptap/pm/state';
import { describe, expect, it, vi } from 'vitest';
import { UnkernedLongRunsExtension } from './composerEditorPerf.ts';

const schema = new Schema({ nodes: { doc: { content: 'paragraph+' }, paragraph: { content: 'text*', group: 'block' }, text: { group: 'inline' } } });
const paragraph = (text: string) => schema.nodes.paragraph!.create(null, text ? schema.text(text) : undefined);
function stateFor(texts: string[]) {
  const plugin = UnkernedLongRunsExtension.config.addProseMirrorPlugins!.call({} as never)[0]!;
  const state = EditorState.create({ schema, doc: schema.nodes.doc!.create(null, texts.map(paragraph)), plugins: [plugin] });
  return { state, plugin };
}
function spans(state: EditorState, plugin: ReturnType<typeof stateFor>['plugin']) {
  return plugin.getState(state)!.find().map((d: any) => [d.from, d.to, d.type.attrs]).sort((a: any, b: any) => a[0] - b[0]);
}
describe('long run decorations', () => {
  it('matches a full scan after edits, split, paste, and join', () => {
    const { state: initial, plugin } = stateFor(['a'.repeat(300), 'short']);
    let state = initial;
    for (const change of [
      (s: EditorState) => s.tr.insertText('x', 20),
      (s: EditorState) => s.tr.insertText(' ', 150),
      (s: EditorState) => s.tr.delete(150, 151),
      (s: EditorState) => s.tr.insertText('b'.repeat(300), s.doc.child(0).nodeSize + 1),
      (s: EditorState) => s.tr.join(s.doc.child(0).nodeSize),
    ]) {
      state = state.apply(change(state));
      const fresh = EditorState.create({ schema, doc: state.doc, plugins: [plugin] });
      expect(spans(state, plugin)).toEqual(spans(fresh, plugin));
    }
  });
  it('scans only the edited textblock', () => {
    const { state } = stateFor(Array(200).fill('a'.repeat(300)));
    let visited = 0;
    const proto = Object.getPrototypeOf(state.doc);
    const original = proto.descendants;
    const spy = vi.spyOn(proto, 'descendants').mockImplementation(function (this: any, callback: any) {
      return original.call(this, (node: any, ...args: any[]) => { if (node.isText) visited++; return callback(node, ...args); });
    });
    state.apply(state.tr.insertText('x', 20));
    spy.mockRestore();
    expect(visited).toBe(1);
  });
});
