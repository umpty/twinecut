import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

export type Answer =
  | { readonly kind: 'password' | 'charset'; readonly value: string }
  | { readonly kind: 'large' | 'keep' | 'stop' };

/** Asks the program for something and returns what it says. */
export function ask(
  command: string,
  details: Readonly<Record<string, unknown>> = {},
): Promise<unknown> {
  return invoke(command, details);
}

/** Tells the program something. A failure is shown by `failed`. */
export function tell(command: string, details: Readonly<Record<string, unknown>> = {}): void {
  ask(command, details).catch((error: unknown) => {
    document.dispatchEvent(new CustomEvent('trouble', { detail: String(error) }));
  });
}

export async function hear(event: string, listener: (payload: unknown) => void): Promise<void> {
  await listen(event, ({ payload }) => {
    listener(payload);
  });
}
