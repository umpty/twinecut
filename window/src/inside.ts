import { button, icon, make } from './dom.ts';
import { ask, tell } from './host.ts';
import { type About, type Row, type Rows, rows as readRows } from './shapes.ts';
import { date, files, size } from './words.ts';

const pause = 150;

/** What is in one archive, folder by folder. */
export class Inside {
  readonly element: HTMLElement;
  readonly #about: About;
  readonly #body = make('tbody');
  readonly #title = make('h2');
  readonly #says = make('p', { 'data-part': 'muted', role: 'status' });
  readonly #search: HTMLInputElement;
  readonly #back: HTMLButtonElement;
  readonly #take: HTMLButtonElement;
  readonly #takeTo: HTMLButtonElement;
  readonly #selected = new Set<string>();
  #rows: readonly Row[] = [];
  #folder = '';
  #anchor = 0;
  #turn = 0;
  #timer: number | undefined;

  constructor(about: About, close: () => void) {
    this.#about = about;
    this.#back = button('Back', () => {
      if (this.#search.value !== '') {
        this.#search.value = '';
        this.#go(this.#folder);
      } else if (this.#folder === '') {
        close();
      } else {
        this.#go(this.#folder.slice(0, Math.max(0, this.#folder.lastIndexOf('/'))));
      }
    });
    this.#search = make('input', {
      type: 'search',
      name: 'search',
      'aria-label': 'Search',
      placeholder: 'Search',
      autocomplete: 'off',
      spellcheck: 'false',
    });
    this.#search.addEventListener('input', () => {
      clearTimeout(this.#timer);
      this.#timer = window.setTimeout(() => this.#go(this.#folder), pause);
    });
    this.#take = button('Take out', () => this.#takeOut(false));
    this.#takeTo = button('Take out to', () => this.#takeOut(true));
    const head = make(
      'tr',
      {},
      make('th', { scope: 'col' }, 'Name'),
      make('th', { scope: 'col' }, 'Size'),
      make('th', { scope: 'col' }, 'Changed'),
    );
    const table = make(
      'table',
      { role: 'grid', 'aria-multiselectable': 'true', 'aria-label': about.name },
      make('thead', {}, head),
      this.#body,
    );
    this.#body.addEventListener('keydown', (event) => this.#key(event));
    this.element = make(
      'section',
      { 'data-part': 'inside' },
      make('div', { 'data-part': 'tools' }, this.#back, this.#title, this.#search),
      make('div', { 'data-part': 'scroll' }, table),
      make(
        'div',
        { 'data-part': 'tools' },
        this.#says,
        this.#take,
        this.#takeTo,
        button('Unpack all', () => tell('take', { only: [], elsewhere: false }), 'primary'),
      ),
    );
    this.#go('');
  }

  #go(folder: string): void {
    const letters = this.#search.value.trim();
    this.#turn += 1;
    const turn = this.#turn;
    const wanted = letters === '' ? ask('folder', { path: folder }) : ask('find', { letters });
    wanted
      .then((value) => {
        // An older answer can arrive after a newer one.
        if (turn === this.#turn) {
          this.#folder = folder;
          this.#show(readRows(value), letters);
        }
      })
      .catch((error: unknown) => {
        this.#says.textContent = String(error);
      });
  }

  #show(found: Rows, letters: string): void {
    this.#rows = found.rows;
    this.#selected.clear();
    this.#anchor = 0;
    const title = this.#folder === '' ? this.#about.name : this.#folder;
    this.#title.textContent = title;
    this.#title.title = title;
    this.#body.replaceChildren(...found.rows.map((row, at) => this.#line(row, at)));
    if (found.rows.length === 0) {
      const words = letters === '' ? 'Empty' : 'Nothing found';
      this.#body.append(make('tr', {}, make('td', { colspan: '3', 'data-part': 'muted' }, words)));
    }
    const { format, files: count, bytes } = this.#about;
    const more = found.count - found.rows.length;
    this.#says.textContent =
      more > 0
        ? `The first ${found.rows.length.toLocaleString('en')} of ${found.count.toLocaleString('en')}`
        : `${format}, ${files(count)}, ${size(bytes)}`;
    this.#mark();
  }

  #line(row: Row, at: number): HTMLTableRowElement {
    const name = make(
      'td',
      { title: row.name },
      icon(row.folder ? 'folder' : row.locked ? 'lock' : 'file'),
      row.name,
    );
    const line = make(
      'tr',
      { tabindex: at === 0 ? '0' : '-1', 'aria-selected': 'false' },
      name,
      make('td', {}, row.folder || row.size === null ? '' : size(row.size)),
      make('td', {}, row.modified === null ? '' : date(row.modified)),
    );
    line.addEventListener('click', (event) => {
      this.#select(at, event.shiftKey, event.metaKey || event.ctrlKey);
    });
    line.addEventListener('dblclick', () => this.#open(row));
    return line;
  }

  #open(row: Row): void {
    if (row.folder) {
      this.#search.value = '';
      this.#go(row.path);
      this.element.querySelector('table')?.scrollIntoView({ block: 'start' });
    }
  }

  #select(at: number, range: boolean, add: boolean): void {
    if (!add) {
      this.#selected.clear();
    }
    const [from, to] = range ? [Math.min(at, this.#anchor), Math.max(at, this.#anchor)] : [at, at];
    for (const { path } of this.#rows.slice(from, to + 1)) {
      if (add && !range && this.#selected.has(path)) {
        this.#selected.delete(path);
      } else {
        this.#selected.add(path);
      }
    }
    if (!range) {
      this.#anchor = at;
    }
    this.#mark(at);
  }

  #mark(focus?: number): void {
    for (const [at, line] of [...this.#body.rows].entries()) {
      const row = this.#rows[at];
      if (row === undefined) {
        continue;
      }
      line.setAttribute('aria-selected', String(this.#selected.has(row.path)));
      if (focus !== undefined) {
        line.tabIndex = at === focus ? 0 : -1;
      }
    }
    if (focus !== undefined) {
      this.#body.rows[focus]?.focus();
    }
    const none = this.#selected.size === 0;
    this.#take.disabled = none;
    this.#takeTo.disabled = none;
  }

  #key(event: KeyboardEvent): void {
    const last = this.#rows.length - 1;
    const line = document.activeElement;
    const now = line instanceof HTMLTableRowElement ? [...this.#body.rows].indexOf(line) : -1;
    const row = this.#rows[now];
    if (row === undefined) {
      return;
    }
    const next = {
      ArrowDown: Math.min(last, now + 1),
      ArrowUp: Math.max(0, now - 1),
      Home: 0,
      End: last,
      PageDown: Math.min(last, now + 10),
      PageUp: Math.max(0, now - 10),
    }[event.key];
    if (next !== undefined) {
      this.#select(next, event.shiftKey, false);
    } else if (event.key === ' ') {
      this.#select(now, false, true);
    } else if (event.key === 'Enter' || event.key === 'ArrowRight') {
      this.#open(row);
    } else if (event.key === 'Backspace' || event.key === 'ArrowLeft') {
      this.#back.click();
    } else if (event.key === 'a' && (event.metaKey || event.ctrlKey)) {
      for (const { path } of this.#rows) {
        this.#selected.add(path);
      }
      this.#mark(now);
    } else {
      return;
    }
    event.preventDefault();
  }

  #takeOut(elsewhere: boolean): void {
    tell('take', { only: [...this.#selected], elsewhere });
  }
}
