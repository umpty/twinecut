import type { Page } from '@playwright/test';

declare global {
  interface Window {
    calls: [string, unknown][];
    say: (event: string, payload: unknown) => void;
  }
}

/** Plays the program behind the page: remembers what it is told and says what a test wants. */
export async function pretend(page: Page, answers: Readonly<Record<string, unknown>>) {
  await page.addInitScript((given: Record<string, unknown>) => {
    const calls: [string, unknown][] = [];
    const callbacks = new Map<number, (message: unknown) => void>();
    const listeners = new Map<string, number>();
    let next = 0;
    Object.assign(window, {
      calls,
      say: (event: string, payload: unknown) => {
        callbacks.get(listeners.get(event) ?? -1)?.({ event, id: 0, payload });
      },
      __TAURI_INTERNALS__: {
        transformCallback: (callback: (message: unknown) => void) => {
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
          const answer = given[command];
          if (typeof answer === 'object' && answer !== null && 'refused' in answer) {
            throw String(answer.refused);
          }
          return answer ?? null;
        },
      },
    });
  }, answers);
}

export async function say(page: Page, event: string, payload: unknown): Promise<void> {
  await page.evaluate(
    ([name, value]) => {
      window.say(name, value);
    },
    [event, payload] as const,
  );
}

/** What the page asked for since the last time, without the start. */
export async function calls(page: Page): Promise<unknown[]> {
  return page.evaluate(() => {
    const start = ['snapshot', 'ready'];
    return window.calls.splice(0).filter(([name]) => !start.includes(name));
  });
}

const off = { lookFirst: false, alwaysFolder: false, showResult: false, trash: false };

export const start = {
  snapshot: { jobs: [], choices: off, inside: null, packing: null, menu: null },
};
