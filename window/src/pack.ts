import { button, make } from './dom.ts';
import { ask, tell } from './host.ts';
import type { Bundle } from './shapes.ts';

const formats = ['zip', '7z'] as const;

function row(label: string, ...controls: readonly HTMLElement[]): HTMLLabelElement {
  return make('label', { 'data-part': 'row' }, make('span', {}, label), ...controls);
}

function secret(name: string): HTMLInputElement {
  return make('input', { type: 'password', name, autocomplete: 'new-password' });
}

/** What goes into the archive, in a few words. */
function says({ shown, count }: Bundle): string {
  if (count === 0) {
    return 'Nothing chosen';
  }
  const more = count - shown.length;
  return `${shown.join(', ')}${more > 0 ? ` and ${more.toLocaleString('en')} more` : ''}`;
}

/** Asks how to pack what was chosen. It stays the same element when something is added. */
export class Packing {
  readonly element: HTMLFormElement;
  readonly #says = make('p', { 'data-part': 'says muted' });
  readonly #problem = make('p', { 'data-part': 'says danger', role: 'alert' });
  readonly #name = make('input', {
    type: 'text',
    name: 'name',
    'aria-label': 'Name',
    required: true,
    autocomplete: 'off',
    spellcheck: 'false',
  });
  readonly #format = make('select', { name: 'format', 'aria-label': 'Kind' });
  readonly #place = button('', () => tell('pick_place'));
  readonly #password = secret('password');
  readonly #again = secret('again');
  readonly #repeat = row('Repeat', this.#again);
  readonly #submit = make('button', { type: 'submit', 'data-part': 'primary' }, 'Pack');
  #given = '';

  constructor(bundle: Bundle, close: () => void) {
    this.#format.append(
      ...formats.map((format) => make('option', { value: format }, `.${format}`)),
    );
    this.element = make(
      'form',
      { 'data-part': 'job pack' },
      make('h2', {}, 'Pack'),
      this.#says,
      make(
        'div',
        { 'data-part': 'actions' },
        button('Add files', () => tell('pick_for_pack', { folders: false })),
        button('Add folders', () => tell('pick_for_pack', { folders: true })),
      ),
      make(
        'div',
        { 'data-part': 'fields' },
        row('Name', this.#name, this.#format),
        make('div', { 'data-part': 'row' }, make('span', { id: 'place' }, 'Place'), this.#place),
        row('Password', this.#password),
        this.#repeat,
      ),
      this.#problem,
      make(
        'div',
        { 'data-part': 'question end' },
        button('Cancel', () => {
          tell('close_pack');
          close();
        }),
        this.#submit,
      ),
    );
    this.#place.setAttribute('aria-describedby', 'place');
    this.element.addEventListener('input', () => this.#check());
    this.element.addEventListener('submit', (event) => {
      event.preventDefault();
      this.#send(close);
    });
    this.update(bundle);
  }

  update(bundle: Bundle): void {
    this.#says.textContent = says(bundle);
    this.#place.textContent = bundle.folder === '' ? 'Choose' : bundle.folder;
    // A name that somebody typed stays.
    if (this.#name.value === this.#given) {
      this.#name.value = bundle.count === 0 ? '' : bundle.name;
      this.#given = this.#name.value;
    }
    this.#submit.disabled = bundle.count === 0;
    this.#check();
  }

  focus(): void {
    this.#name.select();
  }

  #check(): void {
    this.#repeat.hidden = this.#password.value === '';
    this.#problem.textContent = '';
  }

  #send(close: () => void): void {
    const password = this.#password.value;
    if (password !== '' && password !== this.#again.value) {
      this.#problem.textContent = 'The passwords differ';
      this.#again.focus();
      return;
    }
    const way = { name: this.#name.value, format: this.#format.value, password };
    ask('pack', { way }).then(close, (error: unknown) => {
      this.#problem.textContent = String(error);
      this.#name.focus();
    });
  }
}
