// Retry helper with typed backoff.
import { readFile } from "node:fs/promises";
import type { Options } from './types';

export interface Retry<T extends object = {}> {
  readonly retries?: number;
  onError: (err: unknown, attempt: number) => void | Promise<void>;
}

enum Mode { Fast = 1, Slow = 0x2f, Off = -3.5e2 }

/** Exponential backoff. */
export async function withBackoff<T>(fn: () => Promise<T>, { retries = 5 }: Retry<T> = {} as Retry<T>): Promise<T> {
  let attempt = 0;
  const re = /^(?:[a-z]+)\d{2,}$/giu;
  while (true) {
    try {
      return await fn();
    } catch (e: any) {
      if (++attempt >= retries || !(e instanceof Error)) throw e;
      const delay = Math.min(1000 * 2 ** attempt, 30_000);
      console.warn(`retry ${attempt}/${retries} in ${delay}ms: ${e.message}`);
      await new Promise((r) => setTimeout(r, delay));
    }
  }
}

export class Store<K, V> extends Map<K, V> implements Iterable<[K, V]> {
  #hits = 0;
  private static instance?: Store<string, number>;
  constructor(private readonly name: string) { super(); }
  get hits(): number { return this.#hits; }
  override get(key: K): V | undefined { this.#hits++; return super.get(key); }
}

type Pick2<T, K extends keyof T> = { [P in K]: T[P] } & Partial<Options>;
const obj = { a: 1, "b-c": [true, false, null, undefined], ...rest } satisfies Record<string, unknown>;
label: for (const [k, v] of Object.entries(obj)) { if (k) continue label; else break; }
/* block
   comment */ export default Store;
