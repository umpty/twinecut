import { mkdirSync } from 'node:fs';
import { calls, pretend, say, start } from './host.ts';
import { expect, expectAccessible, expectFits, test } from './site.ts';

const pictures = process.env['PICTURES'];

const running = { kind: 'running', files: 12, bytes: 34_000_000, total: 100_000_000 };
const done = {
  kind: 'done',
  path: '/home/kim/photos',
  name: 'photos',
  files: 1204,
  trashed: false,
  problems: [],
};

function job(id: number, name: string, state: object) {
  return { id, name, state };
}

const states = [
  job(1, 'photos.zip', running),
  job(2, 'backup.tar.zst', { ...running, total: null }),
  job(3, 'secret.7z', { kind: 'password', wrong: true }),
  job(4, '\u66f8\u985e.zip', {
    kind: 'charset',
    choices: [
      { charset: 'shift_jis', label: 'Japanese', example: '\u65e5\u672c\u8a9e.txt' },
      { charset: 'gb18030', label: 'Chinese, simplified', example: '\u93c3\u30e6\u6e70\u74be.txt' },
    ],
  }),
  job(5, 'zeros.gz', { kind: 'large' }),
  job(6, 'release.tar.gz', done),
  job(7, 'old.tar', {
    ...done,
    problems: [{ name: '../x', why: 'it points outside of the folder' }],
  }),
  job(8, 'half.rar', { kind: 'damaged', problems: [{ name: 'a.txt', why: 'it ends early' }] }),
  job(9, `${'a very long name '.repeat(12)}.zip`, {
    kind: 'failed',
    why: 'the disk has no room for it',
  }),
];

const rows = [
  { path: 'docs', name: 'docs', folder: true, size: null, modified: 1_614_834_368, locked: false },
  { path: 'a.txt', name: 'a.txt', folder: false, size: 6, modified: 1_614_834_368, locked: false },
  { path: 'b.txt', name: 'b.txt', folder: false, size: 1_500_000, modified: null, locked: true },
];
const inside = { name: 'photos.zip', format: 'zip', files: 2, bytes: 1_500_006 };
const looking = {
  snapshot: { ...start.snapshot, inside },
  folder: { rows, count: 3 },
  find: { rows: rows.slice(1), count: 700 },
};

test('starts with an invitation', async ({ page }) => {
  await pretend(page, start);
  await page.goto('');
  await page.getByRole('main').getByRole('button', { name: 'Open' }).click();
  expect(await calls(page)).toEqual([['pick', { look: false }]]);
  await page.getByRole('button', { name: 'Look inside' }).click();
  expect(await calls(page)).toEqual([['pick', { look: true }]]);
  await say(page, 'drag', true);
  await expect(page.getByRole('main')).toHaveAttribute('data-drop');
  await say(page, 'drag', false);
  await expect(page.getByRole('main')).not.toHaveAttribute('data-drop');
});

test('every state is accessible and fits', async ({ page }) => {
  await pretend(page, { snapshot: { ...start.snapshot, jobs: states } });
  await page.goto('');
  await expect(page.getByRole('listitem').first()).toBeVisible();
  await expectAccessible(page);
  await expectFits(page);
});

test('shows how far it is without taking the focus', async ({ page }) => {
  await pretend(page, start);
  await page.goto('');
  await say(page, 'job', job(1, 'a.zip', { kind: 'waiting' }));
  await say(page, 'job', job(1, 'a.zip', running));
  await expect(page.getByText('12 files, 34.0 MB of 100.0 MB')).toBeVisible();
  await expect(page.getByRole('progressbar', { name: 'a.zip' })).toHaveJSProperty('value', 0.34);
  const stop = page.getByRole('button', { name: 'Stop' });
  await stop.focus();
  await say(page, 'job', job(1, 'a.zip', { ...running, bytes: 50_000_000 }));
  await expect(stop).toBeFocused();
  await stop.click();
  expect(await calls(page)).toEqual([['answer', { id: 1, answer: { kind: 'stop' } }]]);
  await say(page, 'gone', 1);
  await expect(page.getByText('Drop archives here')).toBeVisible();
});

test('asks for the password in the row', async ({ page }) => {
  await pretend(page, start);
  await page.goto('');
  await say(page, 'job', job(3, 'secret.7z', { kind: 'password', wrong: false }));
  const field = page.getByLabel('Password');
  await expect(field).toBeFocused();
  // Another archive does not take the focus away.
  await say(page, 'job', job(4, 'other.zip', done));
  await expect(field).toBeFocused();
  await field.fill('open sesame');
  await page.keyboard.press('Enter');
  expect(await calls(page)).toEqual([
    ['answer', { id: 3, answer: { kind: 'password', value: 'open sesame' } }],
  ]);
  await say(page, 'job', job(3, 'secret.7z', { kind: 'password', wrong: true }));
  await expect(page.getByText('Wrong password')).toBeVisible();
  await expect(field).toHaveValue('');
});

test('lets the reader choose the right name', async ({ page }) => {
  await pretend(page, { snapshot: { ...start.snapshot, jobs: [states[3]] } });
  await page.goto('');
  await page.getByRole('radio', { name: 'Chinese' }).check();
  await page.getByRole('listitem').getByRole('button', { name: 'Unpack' }).click();
  expect(await calls(page)).toEqual([
    ['answer', { id: 4, answer: { kind: 'charset', value: 'gb18030' } }],
  ]);
});

test('says what did not come out and keeps what is whole', async ({ page }) => {
  await pretend(page, { snapshot: { ...start.snapshot, jobs: [states[6], states[7]] } });
  await page.goto('');
  await expect(page.getByText('../x: it points outside of the folder')).toBeVisible();
  await expect(page.getByText('not everything')).toBeVisible();
  await page.getByRole('button', { name: 'Show' }).click();
  await page.getByRole('button', { name: 'Keep what is whole' }).click();
  await page.getByRole('button', { name: 'Close' }).click();
  expect(await calls(page)).toEqual([
    ['show', { id: 7 }],
    ['answer', { id: 8, answer: { kind: 'keep' } }],
    ['forget', { id: 7 }],
  ]);
  await expect(page.getByText('Drop archives here')).toBeVisible();
});

test('keeps the buttons in sight when the work above grows', async ({ page }) => {
  await page.setViewportSize({ width: 640, height: 440 });
  const jobs = states.filter(({ id }) => id === 6 || id === 7);
  await pretend(page, { ...looking, snapshot: { ...looking.snapshot, jobs } });
  await page.goto('');
  await page.getByRole('row', { name: 'a.txt' }).click();
  await expect(page.getByRole('button', { name: 'Take out to' })).toBeInViewport({ ratio: 1 });
});

test('looks inside with the keyboard alone', async ({ page }) => {
  await pretend(page, looking);
  await page.goto('');
  const grid = page.getByRole('grid', { name: 'photos.zip' });
  await grid.getByRole('row', { name: 'docs' }).focus();
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Shift+ArrowDown');
  await expect(grid.getByRole('row', { name: 'a.txt' })).toHaveAttribute('aria-selected', 'true');
  await page.getByRole('button', { name: 'Take out', exact: true }).click();
  await page.getByRole('button', { name: 'Unpack all' }).click();
  expect((await calls(page)).slice(1)).toEqual([
    ['take', { only: ['a.txt', 'b.txt'], elsewhere: false }],
    ['take', { only: [], elsewhere: false }],
  ]);
  await grid.getByRole('row', { name: 'docs' }).focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('heading', { name: 'docs' })).toBeVisible();
  await page.getByRole('button', { name: 'Back' }).click();
  await expect(page.getByRole('heading', { name: 'photos.zip' })).toBeVisible();
  await page.getByLabel('Search').fill('txt');
  await expect(page.getByText('The first 2 of 700')).toBeVisible();
  await expectAccessible(page);
  await expectFits(page);
  await page.getByRole('button', { name: 'Back' }).click();
  await page.getByRole('button', { name: 'Back' }).click();
  await expect(page.getByText('Drop archives here')).toBeVisible();
});

test('asks for the password of an archive that is looked into', async ({ page }) => {
  await pretend(page, start);
  await page.goto('');
  const refused = { file: '/a/b.7z', name: 'b.7z', why: { kind: 'password', wrong: false } };
  await say(page, 'refused', refused);
  await page.getByLabel('Password').fill('x');
  await page.keyboard.press('Enter');
  expect(await calls(page)).toEqual([['look_again', { file: '/a/b.7z', password: 'x' }]]);
  await say(page, 'refused', { ...refused, why: { kind: 'failed', why: 'it is damaged' } });
  await expect(page.getByText('it is damaged')).toBeVisible();
  await page.getByRole('button', { name: 'Close' }).click();
  await expect(page.getByText('Drop archives here')).toBeVisible();
});

test('keeps the settings', async ({ page }) => {
  await pretend(page, start);
  await page.goto('');
  await page.getByRole('button', { name: 'Settings' }).click();
  await page.getByLabel('Move the archive to the trash').check();
  expect(await calls(page)).toEqual([
    [
      'choose',
      { choices: { lookFirst: false, alwaysFolder: false, showResult: false, trash: true } },
    ],
  ]);
  await expectAccessible(page);
  await page.keyboard.press('Escape');
  await expect(page.getByRole('dialog')).toBeHidden();
  await expect(page.getByRole('button', { name: 'Settings' })).toBeFocused();
});

const chosen = { name: 'archive', shown: ['notes', 'a.txt', 'b.txt'], count: 5, folder: 'kim' };

test('packs what was chosen', async ({ page }) => {
  await pretend(page, start);
  await page.goto('');
  await page.getByRole('button', { name: 'Pack' }).click();
  expect(await calls(page)).toEqual([['pick_for_pack', { folders: null }]]);
  await say(page, 'packing', { name: 'archive', shown: [], count: 0, folder: '' });
  const form = page.locator('form[data-part~="pack"]');
  await expect(form.getByRole('button', { name: 'Pack' })).toBeDisabled();
  await expectAccessible(page);
  await form.getByRole('button', { name: 'Add folders' }).click();
  await say(page, 'packing', chosen);
  await expect(form).toContainText('notes, a.txt, b.txt and 2 more');
  await expect(form.getByRole('textbox', { name: 'Name', exact: true })).toHaveValue('archive');
  await form.getByRole('textbox', { name: 'Name', exact: true }).fill('letters');
  await form.getByRole('button', { name: 'Add files' }).click();
  await form.getByRole('button', { name: 'kim' }).click();
  await say(page, 'packing', { ...chosen, folder: 'disk' });
  await expect(form.getByRole('textbox', { name: 'Name', exact: true })).toHaveValue('letters');
  await form.getByLabel('Kind').selectOption('7z');
  await form.getByLabel('Password').fill('one');
  await form.getByLabel('Repeat').fill('two');
  await expectAccessible(page);
  await expectFits(page);
  await calls(page);
  await page.keyboard.press('Enter');
  await expect(form).toContainText('The passwords differ');
  expect(await calls(page)).toEqual([]);
  await form.getByLabel('Repeat').fill('one');
  await page.keyboard.press('Enter');
  await expect(form).toHaveCount(0);
  const way = { name: 'letters', format: '7z', password: 'one' };
  expect(await calls(page)).toEqual([['pack', { way }]]);
});

test('says why it cannot be packed, and lets go of it', async ({ page }) => {
  const packing = { ...start.snapshot, packing: chosen };
  await pretend(page, { snapshot: packing, pack: { refused: 'it needs a name' } });
  await page.goto('');
  const form = page.locator('form[data-part~="pack"]');
  await form.getByRole('button', { name: 'Pack' }).click();
  await expect(form.getByRole('alert')).toHaveText('it needs a name');
  await calls(page);
  await form.getByRole('button', { name: 'Cancel' }).click();
  await expect(form).toHaveCount(0);
  expect(await calls(page)).toEqual([['close_pack', {}]]);
});

test('says so when the program answers nonsense', async ({ page }) => {
  await pretend(page, { snapshot: { jobs: 'none' } });
  await page.goto('');
  await expect(page.getByRole('main')).toContainText('not an object');
});

if (pictures !== undefined) {
  mkdirSync(pictures, { recursive: true });
  for (const scheme of ['light', 'dark'] as const) {
    for (const [name, answers] of Object.entries({
      empty: start,
      jobs: { snapshot: { ...start.snapshot, jobs: states } },
      inside: looking,
      packing: { snapshot: { ...start.snapshot, packing: chosen } },
    })) {
      for (const width of [420, 640, 1024]) {
        test(`${name} ${scheme} ${width}`, async ({ page, browserName }) => {
          await page.setViewportSize({ width, height: 440 });
          await page.emulateMedia({ colorScheme: scheme });
          await pretend(page, answers);
          await page.goto('');
          await page.waitForFunction(() => document.querySelector('main')?.childElementCount);
          const file = `${pictures}/${name}-${scheme}-${width}-${browserName}.png`;
          await page.screenshot({ path: file });
        });
      }
    }
  }
}
