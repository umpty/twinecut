import { button, make } from './dom.ts';
import { type Answer, tell } from './host.ts';
import type { Choice, Job, Line, State } from './shapes.ts';
import { files, size } from './words.ts';

function answer(id: number, reply: Answer): void {
  tell('answer', { id, answer: reply });
}

/** The state in a few words. */
function says(state: State): string {
  switch (state.kind) {
    case 'waiting':
      return 'Waiting';
    case 'running':
      return state.total === null
        ? `${files(state.files)}, ${size(state.bytes)}`
        : `${files(state.files)}, ${size(state.bytes)} of ${size(state.total)}`;
    case 'password':
      return state.wrong ? 'Wrong password' : 'Password needed';
    case 'charset':
      return 'Which name is right?';
    case 'large':
      return 'Far larger than the archive. Unpack anyway?';
    case 'done': {
      if (!state.there) {
        return 'Empty';
      }
      const left = state.problems.some((line) => !line.why.startsWith('is now '));
      const rest = left ? ', not everything' : '';
      return `${files(state.files)} in ${state.name}${rest}`;
    }
    case 'damaged':
      return 'Damaged, nothing was unpacked';
    case 'failed':
      return state.why;
  }
}

function problems(lines: readonly Line[]): HTMLUListElement {
  const list = make('ul', { 'data-part': 'problems', tabindex: '0', 'aria-label': 'Problems' });
  for (const { name, why } of lines) {
    list.append(make('li', {}, name === '' ? why : `${name}: ${why}`));
  }
  return list;
}

function password(id: number): HTMLFormElement {
  const field = make('input', {
    type: 'password',
    name: 'password',
    'aria-label': 'Password',
    autocomplete: 'off',
    required: true,
  });
  const form = make(
    'form',
    { 'data-part': 'question' },
    field,
    make('button', { type: 'submit', 'data-part': 'primary' }, 'Unpack'),
    button('Cancel', () => answer(id, { kind: 'stop' })),
  );
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    answer(id, { kind: 'password', value: field.value });
  });
  return form;
}

function charset(id: number, choices: readonly Choice[]): HTMLFormElement {
  const group = make('fieldset', {}, make('legend', { 'data-part': 'hidden' }, 'Name'));
  for (const [at, choice] of choices.entries()) {
    const radio = make('input', {
      type: 'radio',
      name: `charset-${id}`,
      value: choice.charset,
      checked: at === 0,
    });
    const label = make('span', { 'data-part': 'muted' }, choice.label);
    group.append(make('label', { 'data-part': 'check' }, radio, choice.example, label));
  }
  const form = make(
    'form',
    { 'data-part': 'question' },
    group,
    make('button', { type: 'submit', 'data-part': 'primary' }, 'Unpack'),
    button('Cancel', () => answer(id, { kind: 'stop' })),
  );
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    const chosen = form.querySelector('input:checked');
    if (chosen instanceof HTMLInputElement) {
      answer(id, { kind: 'charset', value: chosen.value });
    }
  });
  return form;
}

function actions(job: Job, remove: () => void): HTMLDivElement {
  const { id, state } = job;
  const group = make('div', { 'data-part': 'actions' });
  const close = button('Close', () => {
    tell('forget', { id });
    remove();
  });
  switch (state.kind) {
    case 'waiting':
    case 'running':
      group.append(button('Stop', () => answer(id, { kind: 'stop' })));
      break;
    case 'large':
      group.append(
        button('Unpack', () => answer(id, { kind: 'large' })),
        button('Cancel', () => answer(id, { kind: 'stop' })),
      );
      break;
    case 'damaged':
      group.append(
        button('Keep what is whole', () => {
          answer(id, { kind: 'keep' });
          remove();
        }),
        close,
      );
      break;
    case 'done':
      if (state.there) {
        group.append(button('Show', () => tell('show', { id })));
      }
      group.append(close);
      break;
    case 'failed':
      group.append(close);
      break;
    default:
  }
  return group;
}

function draw(item: HTMLLIElement, job: Job, remove: () => void): void {
  const { state } = job;
  const wrong =
    state.kind === 'failed' ||
    state.kind === 'damaged' ||
    (state.kind === 'password' && state.wrong);
  const line = make('p', { 'data-part': `says ${wrong ? 'danger' : 'muted'}` }, says(state));
  item.dataset['kind'] = state.kind;
  item.replaceChildren(make('h2', { title: job.name }, job.name), line, actions(job, remove));
  if (state.kind === 'waiting' || state.kind === 'running') {
    const bar = make('progress', { 'aria-label': job.name, max: '1' });
    item.append(bar);
  } else if (state.kind === 'password') {
    item.append(password(job.id));
  } else if (state.kind === 'charset') {
    item.append(charset(job.id, state.choices));
  } else if ((state.kind === 'done' || state.kind === 'damaged') && state.problems.length > 0) {
    item.append(problems(state.problems));
  }
}

function move(item: HTMLLIElement, state: State): void {
  const bar = item.querySelector('progress');
  if (bar !== null && state.kind === 'running') {
    if (state.total === null || state.total === 0) {
      bar.removeAttribute('value');
    } else {
      bar.value = Math.min(1, state.bytes / state.total);
    }
  }
  const line = item.querySelector('[data-part~="says"]');
  if (line !== null) {
    line.textContent = says(state);
  }
}

/** The list of archives. It keeps the element of a job, so that the focus stays where it is. */
export class JobList {
  readonly element: HTMLUListElement = make('ul', {
    'data-part': 'jobs',
    'aria-label': 'Archives',
  });
  readonly #items = new Map<number, HTMLLIElement>();
  readonly #changed: () => void;

  constructor(changed: () => void) {
    this.#changed = changed;
  }

  get isEmpty(): boolean {
    return this.#items.size === 0;
  }

  set(job: Job): void {
    const known = this.#items.get(job.id);
    const busy = job.state.kind === 'running' || job.state.kind === 'waiting';
    const wasBusy = known?.dataset['kind'] === 'running' || known?.dataset['kind'] === 'waiting';
    const item = known ?? make('li', { 'data-part': 'job' });
    if (!(busy && wasBusy)) {
      const hadFocus = item.contains(document.activeElement);
      draw(item, job, () => this.remove(job.id));
      if (known === undefined) {
        this.#items.set(job.id, item);
        this.element.append(item);
      }
      this.#changed();
      const field = item.querySelector('input');
      if (field !== null && (hadFocus || !this.element.contains(document.activeElement))) {
        field.focus();
      } else if (hadFocus) {
        item.querySelector('button')?.focus();
      }
    }
    move(item, job.state);
  }

  remove(id: number): void {
    this.#items.get(id)?.remove();
    this.#items.delete(id);
    this.#changed();
  }
}
