import { button, find, make } from './dom.ts';
import { ask, hear, tell } from './host.ts';
import { Inside } from './inside.ts';
import { JobList } from './jobs.ts';
import { Packing } from './pack.ts';
import {
  about,
  bundle,
  type Choices,
  job,
  type Refused,
  refused,
  snapshot,
  switches,
} from './shapes.ts';

const stage = find('#stage', HTMLElement);
const notice = find('#notice', HTMLParagraphElement);
const dialog = find('#settings', HTMLDialogElement);
const form = find('#settings-form', HTMLFormElement);

let inside: Inside | undefined;
let asking: HTMLElement | undefined;
let packing: Packing | undefined;
const jobs = new JobList(draw);

const empty = make(
  'div',
  { 'data-part': 'empty' },
  make('p', {}, 'Drop archives here'),
  button('Open', () => tell('pick', { look: false }), 'primary'),
);

/** Shows the jobs above whatever else there is. */
function draw(): void {
  const parts = [
    packing?.element,
    asking,
    jobs.isEmpty ? undefined : jobs.element,
    inside?.element,
  ].filter((part) => part !== undefined);
  stage.toggleAttribute('data-inside', inside !== undefined);
  const wanted = parts.length === 0 ? [empty] : parts;
  // Putting back what is there already would take the focus away.
  if (
    wanted.length !== stage.children.length ||
    wanted.some((part, at) => part !== stage.children[at])
  ) {
    stage.replaceChildren(...wanted);
  }
}

function leaveInside(): void {
  tell('close_inside');
  inside = undefined;
  draw();
}

function enter(value: unknown): void {
  asking = undefined;
  inside = new Inside(about(value), leaveInside);
  draw();
}

/** Asks how to pack, or adds what is new to the question that stands there. */
function askToPack(value: unknown): void {
  const chosen = bundle(value);
  if (packing !== undefined) {
    packing.update(chosen);
    return;
  }
  packing = new Packing(chosen, () => {
    packing = undefined;
    draw();
  });
  draw();
  packing.focus();
}

/** An archive that could not be looked into: it has a password or it is something else. */
function refuse({ file, name, why, wrong }: Refused): void {
  const close = button(why === undefined ? 'Cancel' : 'Close', () => {
    asking = undefined;
    draw();
  });
  const title = make('h2', { title: name }, name);
  const words = why ?? (wrong ? 'Wrong password' : 'Password needed');
  const kind = why === undefined ? 'muted' : 'danger';
  const says = make('p', { 'data-part': `says ${kind}` }, words);
  if (why !== undefined) {
    asking = make(
      'div',
      { 'data-part': 'job' },
      title,
      says,
      make('div', { 'data-part': 'actions' }, close),
    );
    draw();
    return;
  }
  const field = make('input', {
    type: 'password',
    name: 'password',
    'aria-label': 'Password',
    autocomplete: 'off',
    required: true,
  });
  const submit = make('button', { type: 'submit', 'data-part': 'primary' }, 'Look inside');
  const question = make('form', { 'data-part': 'question' }, field, submit, close);
  question.addEventListener('submit', (event) => {
    event.preventDefault();
    tell('look_again', { file, password: field.value });
  });
  asking = make('div', { 'data-part': 'job' }, title, says, question);
  draw();
  field.focus();
}

function box(name: string): HTMLInputElement {
  return find(`#settings-form [name="${name}"]`, HTMLInputElement);
}

function fill(choices: Choices): void {
  for (const name of switches) {
    box(name).checked = choices[name];
  }
}

/** Windows only gets the entry in its menu when somebody wants it. */
function offerMenu(on: boolean): void {
  const input = make('input', { type: 'checkbox', checked: on });
  input.addEventListener('change', (event) => {
    event.stopPropagation();
    tell('switch_menu', { on: input.checked });
  });
  const label = make('label', { 'data-part': 'check' }, input, 'Pack in the menu of Explorer');
  form.querySelector('button')?.before(label);
}

form.addEventListener('change', () => {
  tell('choose', {
    choices: Object.fromEntries(switches.map((name) => [name, box(name).checked])),
  });
});

find('#open', HTMLButtonElement).addEventListener('click', () => tell('pick', { look: false }));
find('#look', HTMLButtonElement).addEventListener('click', () => tell('pick', { look: true }));
find('#pack', HTMLButtonElement).addEventListener('click', () =>
  tell('pick_for_pack', { folders: null }),
);
const settings = find('#choices', HTMLButtonElement);
settings.addEventListener('click', () => dialog.showModal());
// WebKit does not give a button the focus when it is clicked, so it has none to give back.
dialog.addEventListener('close', () => settings.focus());

document.addEventListener('trouble', (event) => {
  notice.textContent = event instanceof CustomEvent ? String(event.detail) : '';
});

async function start(): Promise<void> {
  await hear('job', (value) => jobs.set(job(value)));
  await hear('gone', (value) => {
    if (typeof value === 'number') {
      jobs.remove(value);
    }
  });
  await hear('inside', enter);
  await hear('packing', askToPack);
  await hear('refused', (value) => refuse(refused(value)));
  await hear('drag', (value) => stage.toggleAttribute('data-drop', value === true));
  const now = snapshot(await ask('snapshot'));
  fill(now.choices);
  if (now.menu !== undefined) {
    offerMenu(now.menu);
  }
  for (const one of now.jobs) {
    jobs.set(one);
  }
  if (now.inside !== undefined) {
    enter(now.inside);
  }
  if (now.packing !== undefined) {
    askToPack(now.packing);
  }
  draw();
  await ask('ready');
}

start().catch((error: unknown) => {
  stage.replaceChildren(make('p', { 'data-part': 'empty danger' }, String(error)));
  tell('ready');
});
