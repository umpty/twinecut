/** What the program says. Every message is checked before the page believes it. */

export type Line = { readonly name: string; readonly why: string };

export type Choice = {
  readonly charset: string;
  readonly label: string;
  readonly example: string;
};

export type State =
  | { readonly kind: 'waiting' }
  | {
      readonly kind: 'running';
      readonly files: number;
      readonly bytes: number;
      readonly total: number | null;
    }
  | { readonly kind: 'password'; readonly wrong: boolean }
  | { readonly kind: 'charset'; readonly choices: readonly Choice[] }
  | { readonly kind: 'large' }
  | {
      readonly kind: 'done';
      readonly name: string;
      readonly files: number;
      readonly there: boolean;
      readonly trashed: boolean;
      readonly problems: readonly Line[];
    }
  | { readonly kind: 'damaged'; readonly problems: readonly Line[] }
  | { readonly kind: 'failed'; readonly why: string };

export type Job = { readonly id: number; readonly name: string; readonly state: State };

export type About = {
  readonly name: string;
  readonly format: string;
  readonly files: number;
  readonly bytes: number;
};

export type Row = {
  readonly path: string;
  readonly name: string;
  readonly folder: boolean;
  readonly size: number | null;
  readonly modified: number | null;
  readonly locked: boolean;
};

export type Rows = { readonly rows: readonly Row[]; readonly count: number };

export const switches = ['lookFirst', 'alwaysFolder', 'showResult', 'trash'] as const;

export type Choices = Readonly<Record<(typeof switches)[number], boolean>>;

export type Refused = {
  readonly file: string;
  readonly name: string;
  /** Without a reason the archive has a password. */
  readonly why: string | undefined;
  readonly wrong: boolean;
};

/** What was chosen to be packed. */
export type Bundle = {
  readonly name: string;
  readonly shown: readonly string[];
  readonly count: number;
  readonly folder: string;
};

export type Snapshot = {
  readonly jobs: readonly Job[];
  readonly choices: Choices;
  readonly inside: About | undefined;
  readonly packing: Bundle | undefined;
  /** Whether Explorer has the entry to pack. Other systems do not ask. */
  readonly menu: boolean | undefined;
};

type Fields = Readonly<Record<string, unknown>>;

class Unexpected extends Error {}

function fields(value: unknown): Fields {
  if (typeof value !== 'object' || value === null) {
    throw new Unexpected('not an object');
  }
  return Object.fromEntries(Object.entries(value));
}

function text(value: unknown): string {
  if (typeof value !== 'string') {
    throw new Unexpected('not a text');
  }
  return value;
}

function number(value: unknown): number {
  if (typeof value !== 'number') {
    throw new Unexpected('not a number');
  }
  return value;
}

function maybe(value: unknown): number | null {
  return value === null ? null : number(value);
}

function list<T>(value: unknown, read: (item: unknown) => T): readonly T[] {
  if (!Array.isArray(value)) {
    throw new Unexpected('not a list');
  }
  return value.map(read);
}

function line(value: unknown): Line {
  const { name, why } = fields(value);
  return { name: text(name), why: text(why) };
}

function choice(value: unknown): Choice {
  const { charset, label, example } = fields(value);
  return { charset: text(charset), label: text(label), example: text(example) };
}

function state(value: unknown): State {
  const all = fields(value);
  switch (all['kind']) {
    case 'waiting':
      return { kind: 'waiting' };
    case 'large':
      return { kind: 'large' };
    case 'running':
      return {
        kind: 'running',
        files: number(all['files']),
        bytes: number(all['bytes']),
        total: maybe(all['total']),
      };
    case 'password':
      return { kind: 'password', wrong: all['wrong'] === true };
    case 'charset':
      return { kind: 'charset', choices: list(all['choices'], choice) };
    case 'done':
      return {
        kind: 'done',
        name: text(all['name']),
        files: number(all['files']),
        there: all['path'] !== null,
        trashed: all['trashed'] === true,
        problems: list(all['problems'], line),
      };
    case 'damaged':
      return { kind: 'damaged', problems: list(all['problems'], line) };
    case 'failed':
      return { kind: 'failed', why: text(all['why']) };
    default:
      throw new Unexpected('an unknown state');
  }
}

export function job(value: unknown): Job {
  const all = fields(value);
  return { id: number(all['id']), name: text(all['name']), state: state(all['state']) };
}

export function about(value: unknown): About {
  const { name, format, files, bytes } = fields(value);
  return { name: text(name), format: text(format), files: number(files), bytes: number(bytes) };
}

function row(value: unknown): Row {
  const all = fields(value);
  return {
    path: text(all['path']),
    name: text(all['name']),
    folder: all['folder'] === true,
    size: maybe(all['size']),
    modified: maybe(all['modified']),
    locked: all['locked'] === true,
  };
}

export function rows(value: unknown): Rows {
  const all = fields(value);
  return { rows: list(all['rows'], row), count: number(all['count']) };
}

export function refused(value: unknown): Refused {
  const { file, name, why } = fields(value);
  const reason = fields(why);
  return {
    file: text(file),
    name: text(name),
    why: reason['kind'] === 'password' ? undefined : text(reason['why']),
    wrong: reason['wrong'] === true,
  };
}

export function bundle(value: unknown): Bundle {
  const { name, shown, count, folder } = fields(value);
  return { name: text(name), shown: list(shown, text), count: number(count), folder: text(folder) };
}

export function snapshot(value: unknown): Snapshot {
  const { jobs, choices, inside, packing, menu } = fields(value);
  const on = fields(choices);
  return {
    jobs: list(jobs, job),
    choices: {
      lookFirst: on['lookFirst'] === true,
      alwaysFolder: on['alwaysFolder'] === true,
      showResult: on['showResult'] === true,
      trash: on['trash'] === true,
    },
    inside: inside === null ? undefined : about(inside),
    packing: packing === null ? undefined : bundle(packing),
    menu: typeof menu === 'boolean' ? menu : undefined,
  };
}
