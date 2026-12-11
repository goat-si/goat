import { describe, expect, it } from 'vitest';
import { getFilesystemBrowsePath } from '~/runtime-overrides/client-runtime/state/filesystem.ts';
import { browseErrorMessage, browseRequestPath, filterFilesystemBrowseEntries, getFilesystemBrowseTabCompletion } from './browse';

const entries = [
  { name: 'goat', fullPath: '/work/goat' },
  { name: 'goat2', fullPath: '/work/goat2' },
  { name: '.hidden', fullPath: '/work/.hidden' },
];
describe('add-project browsing', () => {
  it('requests the typed prefix only after the directory is truncated', () => {
    expect(browseRequestPath('/work/', 'Go', false)).toBe('/work/');
    expect(browseRequestPath('/work/', 'Go', true)).toBe('/work/Go');
    expect(browseRequestPath('/work/', '', true)).toBe('/work/');
    expect(filterFilesystemBrowseEntries(entries, 'GO').visibleEntries.map((e) => e.name)).toEqual(['goat', 'goat2']);
  });
  it('treats a missing path as a create candidate but surfaces read failures and unavailability', () => {
    expect(browseErrorMessage({ code: 'not_found', reason: 'path_missing', message: 'missing' })).toBeNull();
    expect(browseErrorMessage({ code: 'failed_precondition', reason: 'read_directory_failed', message: 'read failed' })).toBe('read failed');
    expect(browseErrorMessage({ code: 'unavailable', reason: 'not_available', message: 'unavailable' })).toBe('unavailable');
  });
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
