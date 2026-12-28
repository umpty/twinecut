import { expect, test } from 'vitest';
import { about, job, refused, rows, snapshot } from '../../src/shapes.ts';

test('refuses what the program would never say', () => {
  const state = { kind: 'waiting' };
  for (const wrong of [
    null,
    1,
    {},
    { id: '1', name: 'a', state },
    { id: 1, name: 2, state },
    { id: 1, name: 'a', state: { kind: 'other' } },
    { id: 1, name: 'a', state: { kind: 'damaged', problems: 'x' } },
    { id: 1, name: 'a', state: { kind: 'charset', choices: [{ charset: 1 }] } },
  ]) {
    expect(() => job(wrong)).toThrow(/not a|unknown/);
  }
  expect(() => rows({ rows: [{}], count: 1 })).toThrow();
  expect(() => about({ name: 'a' })).toThrow();
  expect(() => refused({ file: 'a', name: 'b', why: { kind: 'failed' } })).toThrow();
  expect(() => snapshot({ jobs: [], choices: null })).toThrow();
});

test('switches are off unless they are on', () => {
  const { choices, inside } = snapshot({
    jobs: [],
    choices: { trash: true, other: 1 },
    inside: null,
    packing: null,
  });
  expect(choices).toEqual({
    lookFirst: false,
    alwaysFolder: false,
    showResult: false,
    trash: true,
  });
  expect(inside).toBeUndefined();
});
