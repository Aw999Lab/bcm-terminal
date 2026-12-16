import { useCallback, useSyncExternalStore } from 'react';
import type { TickerTick } from '../bridge/types';

export interface TickerStore {
  getSnapshot: () => Record<string, TickerTick>;
  getTick: (symbol: string) => TickerTick | undefined;
  setInitial: (ticks: readonly TickerTick[]) => void;
  applyBatch: (batch: readonly TickerTick[]) => void;
  subscribe: (listener: () => void) => () => void;
  subscribeSymbol: (symbol: string, listener: () => void) => () => void;
}

function isSameTick(a: TickerTick | undefined, b: TickerTick): boolean {
  if (!a) return false;
  return (
    Object.is(a.last_price, b.last_price) &&
    Object.is(a.open_price, b.open_price) &&
    Object.is(a.high_price, b.high_price) &&
    Object.is(a.low_price, b.low_price) &&
    Object.is(a.quote_volume, b.quote_volume) &&
    Object.is(a.event_time_ms, b.event_time_ms)
  );
}

/**
 * External high-frequency ticker store that isolates 4Hz+ `ticker-batch` updates
 * from the root `<App />` component tree via per-symbol `useSyncExternalStore`.
 */
export function createTickerStore(): TickerStore {
  let snapshot: Record<string, TickerTick> = {};
  const liveSymbols = new Set<string>();
  const globalListeners = new Set<() => void>();
  const symbolListeners = new Map<string, Set<() => void>>();

  const notify = (changedSymbols: Set<string>) => {
    if (changedSymbols.size === 0) return;
    for (const sym of changedSymbols) {
      const listeners = symbolListeners.get(sym);
      if (listeners) {
        for (const listener of listeners) {
          listener();
        }
      }
    }
    for (const listener of globalListeners) {
      listener();
    }
  };

  return {
    getSnapshot: () => snapshot,
    getTick: (symbol: string) => snapshot[symbol.trim().toUpperCase()],
    setInitial: (ticks: readonly TickerTick[]) => {
      if (ticks.length === 0) return;
      const changed = new Set<string>();
      const next = { ...snapshot };
      for (const tick of ticks) {
        const sym = tick.symbol.trim().toUpperCase();
        if (!sym || !Number.isFinite(tick.last_price)) continue;
        const existing = next[sym];
        if (existing) {
          // Preserve strictly fresher live ticks, but allow online/REST recovery with >= event_time_ms
          if (
            (existing.event_time_ms > 0 && tick.event_time_ms === 0) ||
            existing.event_time_ms > tick.event_time_ms ||
            isSameTick(existing, tick)
          ) {
            continue;
          }
        }
        next[sym] = tick;
        changed.add(sym);
      }
      if (changed.size > 0) {
        snapshot = next;
        notify(changed);
      }
    },
    applyBatch: (batch: readonly TickerTick[]) => {
      if (batch.length === 0) return;
      const changed = new Set<string>();
      let next: Record<string, TickerTick> | null = null;
      for (const tick of batch) {
        const sym = tick.symbol.trim().toUpperCase();
        if (!sym || !Number.isFinite(tick.last_price)) continue;
        const prev = (next ?? snapshot)[sym];
        if (
          prev &&
          liveSymbols.has(sym) &&
          tick.event_time_ms > 0 &&
          prev.event_time_ms > tick.event_time_ms
        ) {
          continue;
        }
        if (tick.event_time_ms > 0) {
          liveSymbols.add(sym);
        }
        if (isSameTick(prev, tick)) continue;
        if (!next) next = { ...snapshot };
        next[sym] = tick;
        changed.add(sym);
      }
      if (next && changed.size > 0) {
        snapshot = next;
        notify(changed);
      }
    },
    subscribe: (listener: () => void) => {
      globalListeners.add(listener);
      return () => {
        globalListeners.delete(listener);
      };
    },
    subscribeSymbol: (symbol: string, listener: () => void) => {
      const norm = symbol.trim().toUpperCase();
      let set = symbolListeners.get(norm);
      if (!set) {
        set = new Set();
        symbolListeners.set(norm, set);
      }
      set.add(listener);
      return () => {
        const current = symbolListeners.get(norm);
        if (!current) return;
        current.delete(listener);
        if (current.size === 0) {
          symbolListeners.delete(norm);
        }
      };
    },
  };
}

/**
 * Subscribe only to a single normalized symbol inside `TickerStore`.
 */
export function useTicker(
  store: TickerStore | undefined,
  symbol: string,
): TickerTick | undefined {
  const norm = symbol.trim().toUpperCase();
  const subscribe = useCallback(
    (onStoreChange: () => void) => (store ? store.subscribeSymbol(norm, onStoreChange) : () => {}),
    [store, norm],
  );
  const getSnapshot = useCallback(
    () => (store ? store.getTick(norm) : undefined),
    [store, norm],
  );
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

/**
 * Subscribe to the first available symbol among candidate ticker keys with a single
 * `useSyncExternalStore` subscription (deduplicating identical candidate symbols).
 */
export function useFirstTicker(
  store: TickerStore | undefined,
  candidates: readonly string[],
): TickerTick | undefined {
  const key = candidates
    .map((s) => s.trim().toUpperCase())
    .filter((s, idx, arr) => Boolean(s) && arr.indexOf(s) === idx)
    .join('\0');
  const subscribe = useCallback(
    (onStoreChange: () => void) => {
      if (!store || !key) return () => {};
      const syms = key.split('\0');
      const unsubs = syms.map((s) => store.subscribeSymbol(s, onStoreChange));
      return () => {
        for (const unsub of unsubs) unsub();
      };
    },
    [store, key],
  );
  const getSnapshot = useCallback(() => {
    if (!store || !key) return undefined;
    for (const s of key.split('\0')) {
      const tick = store.getTick(s);
      if (tick) return tick;
    }
    return undefined;
  }, [store, key]);
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}
