import { beforeAll, expect, test, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import markup from '../../index.html?raw';

type Callback = (message: unknown) => void;

const calls: [string, unknown][] = [];
const callbacks = new Map<number, Callback>();
const listeners = new Map<string, number>();
const rows = [
  { path: 'docs', name: 'docs', folder: true, size: null, modified: 1, locked: false },
  { path: 'a', name: 'a', folder: false, size: 6, modified: null, locked: false },
  { path: 'b', name: 'b', folder: false, size: null, modified: 1, locked: true },
];
const none = { rows: [], count: 0 };
let folder: unknown = { rows, count: 9 };
let next = 0;
let refuse = true;

function say(event: string, payload: unknown): void {
  callbacks.get(listeners.get(event) ?? -1)?.({ event, id: 0, payload });
}

function told(): [string, unknown][] {
  return calls.splice(0);
}

function button(name: string): HTMLButtonElement {
  const found = [...document.querySelectorAll('button')].find((one) => one.textContent === name);
  if (found === undefined) {
    throw new Error(`there is no button ${name}`);
  }
  return found;
}

function key(name: string, more: KeyboardEventInit = {}): void {
  const options = { key: name, bubbles: true, cancelable: true, ...more };
  document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', options));
}

function selected(): (string | null | undefined)[] {
  return [...document.querySelectorAll('[aria-selected="true"] td:first-child')].map(
    (cell) => cell.textContent,
  );
}

const main = () => document.querySelector('main')?.textContent ?? '';

beforeAll(async () => {
  Object.assign(window, {
    __TAURI_INTERNALS__: {
      transformCallback: (callback: Callback) => {
        next += 1;
        callbacks.set(next, callback);
        return next;
      },
      invoke: async (command: string, details: Record<string, unknown>) => {
        if (command === 'plugin:event|listen') {
          listeners.set(String(details['event']), Number(details['handler']));
          return next;
        }
        calls.push([command, details]);
        if (command === 'show') {
          return Promise.reject('it is not there any more');
        }
        if (command === 'pack' && refuse) {
          return Promise.reject('it needs a name');
        }
        const running = { kind: 'running', files: 1, bytes: 5, total: 0 };
        return {
          snapshot: {
            jobs: [{ id: 1, name: 'first', state: running }],
            choices: { trash: true },
            inside: null,
            packing: null,
            menu: true,
          },
          folder,
          find: none,
        }[command];
      },
    },
  });
  document.body.replaceWith(new DOMParser().parseFromString(markup, 'text/html').body);
  await import('../../src/main.ts');
  await vi.waitFor(() => expect(calls.at(-1)?.[0]).toBe('ready'));
  told();
});

test('draws every state of a job', () => {
  expect(main()).toContain('1 file, 5 B of 0 B');
  const problems = [
    { name: '', why: 'all of it' },
    { name: 'a', why: 'one' },
  ];
  const done = { kind: 'done', path: '/a', name: 'a', files: 2, trashed: false, problems: [] };
  for (const [state, words] of [
    [{ kind: 'waiting' }, 'Waiting'],
    [{ kind: 'running', files: 1, bytes: 5, total: 10 }, '5 B of 10 B'],
    [{ kind: 'running', files: 1, bytes: 5, total: null }, '1 file, 5 B'],
    [{ kind: 'large' }, 'Unpack anyway'],
    [{ kind: 'password', wrong: false }, 'Password needed'],
    [{ kind: 'password', wrong: true }, 'Wrong password'],
    [{ kind: 'damaged', problems }, 'a: one'],
    [{ kind: 'failed', why: 'no room' }, 'no room'],
    [{ ...done, path: null }, 'Empty'],
    [{ ...done, problems }, '2 files in a, not everything'],
    [done, '2 files in a'],
  ] as const) {
    say('job', { id: 1, name: 'first', state });
    expect(main()).toContain(words);
  }
  say('job', {
    id: 1,
    name: 'first',
    state: { ...done, problems: [{ name: 'a', why: 'is now b' }] },
  });
  expect(main()).toContain('2 files in a');
  expect(main()).not.toContain('not everything');
});

test('passes every answer on', async () => {
  const state = (kind: string, more = {}) =>
    say('job', { id: 2, name: 'x', state: { kind, ...more } });
  const expectAnswer = (answer: object) => expect(told()).toEqual([['answer', { id: 2, answer }]]);
  // Somebody who is busy in the list keeps the focus, so nobody is.
  document.querySelector<HTMLElement>(':focus')?.blur();
  state('waiting');
  button('Stop').click();
  expectAnswer({ kind: 'stop' });
  state('large');
  button('Unpack').click();
  expectAnswer({ kind: 'large' });
  button('Cancel').click();
  expectAnswer({ kind: 'stop' });
  state('password', { wrong: false });
  await userEvent.keyboard('secret{Enter}');
  expectAnswer({ kind: 'password', value: 'secret' });
  button('Cancel').click();
  expectAnswer({ kind: 'stop' });
  const one = { charset: 'a', label: 'A', example: '1' };
  state('charset', { choices: [one, { ...one, charset: 'b' }] });
  button('Unpack').click();
  expectAnswer({ kind: 'charset', value: 'a' });
  button('Cancel').click();
  expectAnswer({ kind: 'stop' });
  state('damaged', { problems: [] });
  button('Keep what is whole').click();
  expectAnswer({ kind: 'keep' });
  say('gone', 'nonsense');
  say('gone', 7);

  button('Show').click();
  expect(told()).toEqual([['show', { id: 1 }]]);
  await vi.waitFor(() =>
    expect(document.querySelector('#notice')?.textContent).toBe('it is not there any more'),
  );
  button('Close').click();
  expect(told()).toEqual([['forget', { id: 1 }]]);
  expect(main()).toContain('Drop archives here');
});

test('the bar and the settings', async () => {
  button('Look inside').click();
  document.querySelector<HTMLButtonElement>('#open')?.click();
  document.querySelector<HTMLButtonElement>('main button')?.click();
  expect(told()).toEqual([
    ['pick', { look: true }],
    ['pick', { look: false }],
    ['pick', { look: false }],
  ]);
  say('drag', true);
  expect(document.querySelector('main')?.hasAttribute('data-drop')).toBe(true);
  say('drag', false);
  button('Settings').click();
  document.querySelector<HTMLInputElement>('[name="lookFirst"]')?.click();
  expect(told()).toEqual([
    [
      'choose',
      { choices: { lookFirst: true, alwaysFolder: false, showResult: false, trash: true } },
    ],
  ]);
  button('Done').click();
  await vi.waitFor(() => expect(document.activeElement?.id).toBe('choices'));
});

test('an archive that cannot be looked into', async () => {
  const refused = { file: '/b', name: 'b', why: { kind: 'password', wrong: true } };
  say('refused', refused);
  expect(main()).toContain('Wrong password');
  await userEvent.keyboard('x{Enter}');
  expect(told()).toEqual([['look_again', { file: '/b', password: 'x' }]]);
  button('Cancel').click();
  say('refused', { ...refused, why: { kind: 'password', wrong: false } });
  expect(main()).toContain('Password needed');
  say('refused', { ...refused, why: { kind: 'failed', why: 'nothing' } });
  expect(main()).toContain('nothing');
  button('Close').click();
  expect(main()).toContain('Drop archives here');
});

test('walks through an archive', async () => {
  const about = { name: 'c.zip', format: 'zip', files: 2, bytes: 6 };
  say('inside', about);
  await vi.waitFor(() => expect(main()).toContain('The first 3 of 9'));
  document.querySelector<HTMLTableRowElement>('tbody tr')?.click();
  expect(selected()).toEqual(['docs']);
  key('ArrowDown');
  key('ArrowDown', { shiftKey: true });
  expect(selected()).toEqual(['a', 'b']);
  key('End');
  key('ArrowUp');
  key('PageDown');
  key('PageUp');
  key('Home');
  expect(selected()).toEqual(['docs']);
  key(' ');
  expect(selected()).toEqual([]);
  key('a', { ctrlKey: true });
  expect(selected()).toEqual(['docs', 'a', 'b']);
  key('x');
  told();
  button('Take out').click();
  button('Take out to').click();
  button('Unpack all').click();
  expect(told()).toEqual([
    ['take', { only: ['docs', 'a', 'b'], elsewhere: false }],
    ['take', { only: ['docs', 'a', 'b'], elsewhere: true }],
    ['take', { only: [], elsewhere: false }],
  ]);

  folder = { rows: rows.slice(1), count: 2 };
  document.querySelectorAll('tbody tr')[1]?.dispatchEvent(new MouseEvent('dblclick'));
  key('Enter');
  await vi.waitFor(() => expect(document.querySelector('main h2')?.textContent).toBe('docs'));
  expect(told()).toEqual([['folder', { path: 'docs' }]]);
  document.querySelector<HTMLTableRowElement>('tbody tr')?.click();
  key('Backspace');
  await vi.waitFor(() => expect(document.querySelector('main h2')?.textContent).toBe('c.zip'));
  told();

  const search = document.querySelector<HTMLInputElement>('[name="search"]');
  await userEvent.type(search ?? document.body, 'zz');
  await vi.waitFor(() => expect(main()).toContain('Nothing found'));
  folder = none;
  button('Back').click();
  await vi.waitFor(() => expect(main()).toContain('Empty'));
  folder = 'nonsense';
  await userEvent.type(search ?? document.body, ' ');
  await vi.waitFor(() => expect(main()).toContain('not an object'));
  button('Back').click();
  button('Back').click();
  expect(main()).toContain('Drop archives here');
});

test('asks how to pack', async () => {
  const field = (name: string) => {
    const found = document.querySelector(`main [name="${name}"]`);
    if (!(found instanceof HTMLInputElement)) {
      throw new Error(`there is no field ${name}`);
    }
    return found;
  };
  const submit = () => document.querySelector<HTMLFormElement>('main form')?.requestSubmit();
  told();
  document.querySelector<HTMLButtonElement>('#pack')?.click();
  say('packing', { name: 'archive', shown: [], count: 0, folder: '' });
  expect(main()).toContain('Nothing chosen');
  for (const name of ['Add files', 'Add folders', 'Choose']) {
    button(name).click();
  }
  say('packing', { name: 'notes', shown: ['notes'], count: 1, folder: 'kim' });
  expect(field('name').value).toBe('notes');
  expect(told()).toEqual([
    ['pick_for_pack', { folders: null }],
    ['pick_for_pack', { folders: false }],
    ['pick_for_pack', { folders: true }],
    ['pick_place', {}],
  ]);
  await userEvent.type(field('password'), 'one');
  submit();
  expect(main()).toContain('The passwords differ');
  await userEvent.type(field('again'), 'one');
  submit();
  await vi.waitFor(() => expect(main()).toContain('it needs a name'));
  refuse = false;
  submit();
  await vi.waitFor(() => expect(main()).toContain('Drop archives here'));
  const way = { name: 'notes', format: 'zip', password: 'one' };
  expect(told()).toEqual([
    ['pack', { way }],
    ['pack', { way }],
  ]);
  say('packing', { name: 'archive', shown: ['a', 'b', 'c'], count: 4, folder: 'kim' });
  expect(main()).toContain('a, b, c and 1 more');
  button('Cancel').click();
  expect(told()).toEqual([['close_pack', {}]]);
});

test('switches the entry in the menu of Explorer', () => {
  const boxes = document.querySelectorAll<HTMLInputElement>('#settings-form input');
  const last = [...boxes].at(-1);
  expect(last?.checked).toBe(true);
  last?.click();
  expect(told()).toEqual([['switch_menu', { on: false }]]);
});
