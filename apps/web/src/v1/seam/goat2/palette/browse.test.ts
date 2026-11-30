import { describe, expect, it } from 'vitest';
import { getFilesystemBrowsePath } from '@goat/client-runtime/state/filesystem';
import { filterFilesystemBrowseEntries, getFilesystemBrowseTabCompletion } from './browse';

const entries = [
  { name: 'goat', fullPath: '/work/goat' },
  { name: 'goat2', fullPath: '/work/goat2' },
  { name: '.hidden', fullPath: '/work/.hidden' },
];
describe('add-project browsing', () => {
  it('splits a typed path into the directory request and filter', () => {
    expect(getFilesystemBrowsePath('/work/go')).toMatchObject({ isBrowsing: true, directoryPath: '/work/', filterQuery: 'go' });
    expect(getFilesystemBrowsePath('~/')).toMatchObject({ directoryPath: '~/', filterQuery: '' });
  });
  it('hides dot folders until explicitly requested', () => {
    expect(filterFilesystemBrowseEntries(entries, '').visibleEntries.map((entry) => entry.name)).toEqual(['goat', 'goat2']);
    expect(filterFilesystemBrowseEntries(entries, '.').visibleEntries.map((entry) => entry.name)).toEqual(['.hidden']);
  });
  it('extends the common prefix, then completes a single folder', () => {
    expect(getFilesystemBrowseTabCompletion(entries, 'go')).toEqual({ name: 'goat', isComplete: false });
    expect(getFilesystemBrowseTabCompletion(entries, 'goat2')).toEqual({ name: 'goat2', isComplete: true });
    expect(getFilesystemBrowseTabCompletion(entries, 'z')).toBeNull();
  });
});
