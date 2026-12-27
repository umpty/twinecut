const units = ['KB', 'MB', 'GB', 'TB', 'PB'] as const;
const step = 1000;

/** A size as the file managers of today show it. */
export function size(bytes: number): string {
  if (bytes < step) {
    return `${bytes} B`;
  }
  let value = bytes / step;
  let unit = 0;
  // What would be shown as 1000.0 belongs to the next unit.
  while (value >= step - 0.05 && unit < units.length - 1) {
    value /= step;
    unit += 1;
  }
  return `${value.toFixed(1)} ${units[unit]}`;
}

export function files(count: number): string {
  return `${count.toLocaleString('en')} ${count === 1 ? 'file' : 'files'}`;
}

const moment = new Intl.DateTimeFormat('sv', { dateStyle: 'short', timeStyle: 'short' });

export function date(seconds: number): string {
  const day = new Date(seconds * 1000);
  return Number.isNaN(day.getTime()) ? '' : moment.format(day);
}
