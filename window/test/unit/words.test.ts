import { expect, test } from 'vitest';
import { date, files, size } from '../../src/words.ts';

test('sizes are short', () => {
  expect([0, 999, 1000, 999_949, 999_950, 5e18].map(size)).toEqual([
    '0 B',
    '999 B',
    '1.0 KB',
    '999.9 KB',
    '1.0 MB',
    '5000.0 PB',
  ]);
});

test('counts and dates', () => {
  expect([files(1), files(1204)]).toEqual(['1 file', '1,204 files']);
  expect(date(1_614_834_368)).toMatch(/^2021-03-04 \d\d:\d\d$/);
  expect(date(1e18)).toBe('');
});
