import { describe, expect, it, vi } from 'vitest';
import { ensureCopyLobbyReady, run as runCopyTrading } from './scenarios/02-copy-trading.mjs';

/**
 * Minimal Playwright Page/Locator harness for 02-copy-trading scenario tests.
 * Models `getByRole`, `locator`, `.or()` Set deduplication, `.first()`, strict-mode
 * checks on `waitFor`/`click`/`isVisible`, and lobby/detail/watched state transitions.
 */
function createFakeCopyTradingPage({
  backButtonText = '← 返回带单列表',
  backButtonTestId = null,
  startInDetail = false,
  startLobbyTab = 'all',
  detailMode = 'loaded',
  lobbyMode = 'loaded',
  lobbyErrorText = '大厅加载异常：All endpoints failed',
  failAfterWatch = false,
  delayedMount = false,
  lobbySettleDelayMs = 0,
} = {}) {
  const state = {
    view: startInDetail ? 'detail' : 'lobby',
    lobbyTab: startLobbyTab,
    enteredAllTab: false,
    detailMode,
    lobbyMode,
    watched: false,
    timelineClicked: false,
    backClicks: 0,
    screenshotCount: 0,
    mounted: !delayedMount,
    hangNavigationWithoutNoWaitAfter: false,
    clickHistory: [],
  };

  if (delayedMount) {
    setTimeout(() => {
      state.mounted = true;
    }, 15);
  }
  if (lobbySettleDelayMs > 0) {
    setTimeout(() => {
      if (state.lobbyMode === 'loading-then-loaded') {
        state.lobbyMode = 'loaded';
      } else if (state.lobbyMode === 'loading-then-error') {
        state.lobbyMode = 'error';
      }
    }, lobbySettleDelayMs);
  }

  function getVisibleButtons() {
    if (!state.mounted) return [];
    const buttons = [
      { id: 'nav-copy', name: '跟单交易', testId: null, onClick: () => {} },
    ];
    if (state.view === 'lobby') {
      buttons.push({
        id: 'tab-all',
        name: '全部公域项目',
        testId: null,
        onClick: () => {
          state.lobbyTab = 'all';
          state.enteredAllTab = true;
        },
      });
      buttons.push({
        id: 'tab-watched',
        name: `我的监控 (${state.watched ? 1 : 0})`,
        testId: null,
        onClick: () => {
          state.lobbyTab = 'watched';
        },
      });
    } else if (state.view === 'detail') {
      buttons.push({
        id: 'back-btn',
        name: backButtonText,
        testId: backButtonTestId,
        onClick: () => {
          state.backClicks += 1;
          state.detailMode = 'loaded';
          state.view = 'lobby';
        },
      });
      if (state.detailMode === 'loaded') {
        if (!state.watched) {
          buttons.push({
            id: 'watch-btn',
            name: '观察池',
            testId: null,
            onClick: () => {
              state.watched = true;
            },
          });
        } else {
          if (state.twoStepUnwatch && state.confirmingUnwatch) {
            buttons.push({
              id: 'confirm-unwatch-btn',
              name: '确认移除',
              testId: null,
              onClick: () => {
                state.confirmingUnwatch = false;
                state.watched = false;
              },
            });
          } else {
            buttons.push({
              id: 'unwatch-btn',
              name: '取消监控',
              testId: null,
              onClick: () => {
                if (state.twoStepUnwatch) {
                  state.confirmingUnwatch = true;
                } else {
                  state.watched = false;
                }
              },
            });
          }
        }
        buttons.push({
          id: 'timeline-btn',
          name: '操作时间线 (3)',
          testId: null,
          onClick: () => {
            state.timelineClicked = true;
          },
        });
      }
    }
    return buttons;
  }

  function matchByRoleButton(name) {
    return getVisibleButtons().filter((b) =>
      name instanceof RegExp ? name.test(b.name) : b.name === name,
    );
  }

  function matchBySelector(selector, options = {}) {
    if (!state.mounted) return [];
    if (selector === '.ct-container') {
      return [
        {
          id: 'ct-container',
          name: 'container',
          onClick: () => {},
          innerText: async () => buildLobbyText(),
        },
      ];
    }
    if (selector === '.ct-card') {
      if (state.view !== 'lobby' || state.lobbyTab !== 'all') return [];
      if (
        state.lobbyMode === 'error' ||
        state.lobbyMode === 'empty' ||
        state.lobbyMode === 'loading-then-loaded' ||
        state.lobbyMode === 'loading-then-error'
      ) {
        return [];
      }
      return [
        {
          id: 'card-1',
          name: '鎏渊',
          onClick: () => {
            state.view = 'detail';
          },
        },
      ];
    }
    if (selector === '.ct-container button' && options.hasText) {
      return getVisibleButtons().filter((b) => options.hasText.test(b.name));
    }
    if (selector === '.ct-container table tbody tr') {
      if (state.view !== 'lobby' || state.lobbyTab !== 'watched' || !state.watched) return [];
      return [
        {
          id: 'watched-row-1',
          name: '鎏渊',
          getByRole: (role, opts) =>
            makeLocator(
              () =>
                role === 'button'
                  ? [
                      {
                        id: 'watched-detail-btn',
                        name: opts.name,
                        onClick: () => {
                          state.view = 'detail';
                        },
                      },
                    ]
                  : [],
              `${selector} >> ${opts.name}`,
            ),
        },
      ];
    }
    if (selector === 'button[data-testid="ct-back-to-list"]') {
      return getVisibleButtons().filter((b) => b.testId === 'ct-back-to-list');
    }
    return [];
  }

  function assertStrict(items, desc) {
    if (items.length > 1) {
      throw new Error(`strict mode violation: ${desc} resolved to ${items.length} elements`);
    }
  }

  async function waitForVisible(resolver, desc, timeout = 500) {
    const deadline = Date.now() + timeout;
    while (true) {
      const items = resolver();
      assertStrict(items, desc);
      if (items.length === 1) return items[0];
      if (Date.now() >= deadline) {
        throw new Error(`locator.waitFor: Timeout ${timeout}ms exceeded waiting for ${desc}`);
      }
      await new Promise((r) => setTimeout(r, 5));
    }
  }

  function buildLobbyText() {
    if (!state.mounted) return '';
    if (state.view === 'lobby' && state.lobbyTab === 'all') {
      if (state.lobbyMode === 'error') return lobbyErrorText;
      if (state.lobbyMode === 'cached-plus-error') return `${lobbyErrorText}\n鎏渊`;
      if (state.lobbyMode === 'empty') return '未查询到符合筛选条件的带单项目';
      if (state.lobbyMode === 'loading-then-loaded' || state.lobbyMode === 'loading-then-error') {
        return '正在加载公域带单项目，请稍候...';
      }
      return '鎏渊';
    }
    return '';
  }

  function makeFakeDomContainer() {
    if (!state.mounted) return null;
    const isLoading =
      state.view === 'lobby' &&
      state.lobbyTab === 'all' &&
      (state.lobbyMode === 'loading-then-loaded' || state.lobbyMode === 'loading-then-error');
    const hasCards = matchBySelector('.ct-card').length > 0;
    return {
      textContent: buildLobbyText(),
      querySelector: (sel) => {
        if (sel === '.ct-loading-banner') return isLoading ? {} : null;
        if (sel === '.ct-refresh-btn') {
          return {
            hasAttribute: (attr) => attr === 'disabled' && isLoading,
            textContent: isLoading ? '刷新中...' : '刷新榜单',
          };
        }
        if (sel === '.ct-card') return hasCards ? {} : null;
        return null;
      },
    };
  }

  function makeLocator(resolver, desc) {
    return {
      first: () =>
        makeLocator(() => {
          const items = resolver();
          return items.length > 0 ? [items[0]] : [];
        }, `${desc}.first()`),
      or: (other) =>
        makeLocator(() => {
          const seen = new Set();
          const merged = [];
          for (const item of [...resolver(), ...other._resolve()]) {
            const key = item.id ?? item.name;
            if (!seen.has(key)) {
              seen.add(key);
              merged.push(item);
            }
          }
          return merged;
        }, `${desc}.or(${other._desc})`),
      _resolve: resolver,
      _desc: desc,
      count: async () => resolver().length,
      innerText: async () => {
        const items = resolver();
        assertStrict(items, desc);
        if (items[0]?.innerText) return items[0].innerText();
        return '';
      },
      isVisible: async () => {
        const items = resolver();
        assertStrict(items, desc);
        return items.length === 1;
      },
      waitFor: async ({ state: waitState = 'visible', timeout = 500 } = {}) => {
        if (waitState === 'visible') {
          await waitForVisible(resolver, desc, timeout);
        }
      },
      click: async (opts) => {
        const items = resolver();
        assertStrict(items, desc);
        if (items.length === 0) {
          throw new Error(`locator.click: Timeout 30000ms exceeded.\nCall log:\n  - waiting for ${desc}`);
        }
        state.clickHistory.push({ id: items[0].id, opts: opts ?? null });
        if (
          items[0].id === 'back-btn' &&
          opts?.noWaitAfter !== true &&
          state.hangNavigationWithoutNoWaitAfter
        ) {
          throw new Error(
            'locator.click: Timeout 30000ms exceeded.\n  - waiting for scheduled navigations to finish',
          );
        }
        items[0].onClick();
      },
      getByRole: (role, opts) => {
        const items = resolver();
        assertStrict(items, desc);
        if (items[0]?.getByRole) {
          return items[0].getByRole(role, opts);
        }
        return makeLocator(() => [], `${desc} >> role=${role}`);
      },
    };
  }

  const page = {
    state,
    bringToFront: vi.fn().mockResolvedValue(undefined),
    getByRole: (role, { name } = {}) => {
      if (role !== 'button') return makeLocator(() => [], `getByRole('${role}')`);
      const desc = `getByRole('button', { name: ${name instanceof RegExp ? name : `'${name}'`} })`;
      return makeLocator(() => matchByRoleButton(name), desc);
    },
    getByText: (text) =>
      makeLocator(
        () =>
          state.mounted && state.view === 'detail' && state.detailMode === 'loaded' && text === '项目表现'
            ? [{ id: 'perf-heading', name: '项目表现' }]
            : [],
        `getByText('${text}')`,
      ),
    locator: (selector, options) => makeLocator(() => matchBySelector(selector, options), `locator('${selector}')`),
    waitForFunction: async (fn, arg, { timeout = 500 } = {}) => {
      const deadline = Date.now() + timeout;
      while (true) {
        const prevDoc = globalThis.document;
        globalThis.document = {
          querySelector: (sel) => (sel === '.ct-container' ? makeFakeDomContainer() : null),
        };
        let ok = false;
        try {
          ok = Boolean(fn(arg));
        } finally {
          if (prevDoc === undefined) {
            delete globalThis.document;
          } else {
            globalThis.document = prevDoc;
          }
        }
        if (ok) return;
        if (Date.now() >= deadline) {
          throw new Error(`page.waitForFunction: Timeout ${timeout}ms exceeded`);
        }
        await new Promise((r) => setTimeout(r, 5));
      }
    },
    evaluate: vi.fn().mockImplementation(async () => {
      if (state.mounted && state.view === 'lobby' && state.lobbyTab === 'all') {
        return '鎏渊';
      }
      return null;
    }),
  };

  const ctx = {
    screenshot: vi.fn().mockImplementation(async () => {
      state.screenshotCount += 1;
      if (failAfterWatch && state.screenshotCount === 1) {
        throw new Error('simulated screenshot failure after watching trader');
      }
    }),
  };

  return { page, ctx, state };
}

describe('dogfood 02-copy-trading scenario', () => {
  it('succeeds against legacy v0.5.3 UI with "← 项目的列表" back button and returns to lobby', async () => {
    const { page, ctx, state } = createFakeCopyTradingPage({
      backButtonText: '← 项目的列表',
      backButtonTestId: null,
    });

    const result = await runCopyTrading(page, ctx);

    expect(result).toEqual({ testedTrader: '鎏渊', cleanedUp: true });
    expect(state.watched).toBe(false);
    expect(state.view).toBe('lobby');
    expect(state.backClicks).toBeGreaterThanOrEqual(2);
  });

  it('succeeds via data-testid="ct-back-to-list" even if button copy changes in future releases', async () => {
    const { page, ctx, state } = createFakeCopyTradingPage({
      backButtonText: '← 返回列表页',
      backButtonTestId: 'ct-back-to-list',
    });

    const result = await runCopyTrading(page, ctx);

    expect(result).toEqual({ testedTrader: '鎏渊', cleanedUp: true });
    expect(state.watched).toBe(false);
    expect(state.view).toBe('lobby');
  });

  it('cleans up temporary watch and returns to lobby in finally when v0.5.3 run fails mid-detail', async () => {
    const { page, ctx, state } = createFakeCopyTradingPage({
      backButtonText: '← 项目的列表',
      backButtonTestId: null,
      failAfterWatch: true,
    });

    await expect(runCopyTrading(page, ctx)).rejects.toThrow('simulated screenshot failure');
    expect(state.watched).toBe(false);
    expect(state.view).toBe('lobby');
    expect(state.backClicks).toBe(1);
  });

  it('recovers back to public lobby from v0.5.3 detail view even if previous tab was watched', async () => {
    const { page, ctx, state } = createFakeCopyTradingPage({
      backButtonText: '← 项目的列表',
      backButtonTestId: null,
      startInDetail: true,
      startLobbyTab: 'watched',
    });

    const result = await runCopyTrading(page, ctx);

    expect(result).toEqual({ testedTrader: '鎏渊', cleanedUp: true });
    expect(state.enteredAllTab).toBe(true);
    expect(state.watched).toBe(false);
    expect(state.view).toBe('lobby');
    expect(state.backClicks).toBeGreaterThanOrEqual(3);
  });

  it('recovers from loading/error fallback ("← 返回大厅") and waits when ensureCopyLobbyReady mounts asynchronously', async () => {
    const { page, state } = createFakeCopyTradingPage({
      backButtonText: '← 返回大厅',
      backButtonTestId: 'ct-back-to-list',
      startInDetail: true,
      detailMode: 'error',
      startLobbyTab: 'watched',
      delayedMount: true,
    });

    await ensureCopyLobbyReady(page);

    expect(state.view).toBe('lobby');
    expect(state.lobbyTab).toBe('all');
    expect(state.backClicks).toBe(1);
  });

  it('fails fast with backend error text when lobby renders 大厅加载异常 instead of waiting for timeout', async () => {
    const { page, ctx } = createFakeCopyTradingPage({
      lobbyMode: 'cached-plus-error',
      lobbyErrorText: '大厅加载异常：All endpoints failed (451)',
    });

    await expect(runCopyTrading(page, ctx)).rejects.toThrow(/大厅加载异常：All endpoints failed/);
  });

  it('fails explicitly when lobby finishes loading with 0 cards', async () => {
    const { page, ctx } = createFakeCopyTradingPage({
      lobbyMode: 'empty',
    });

    await expect(runCopyTrading(page, ctx)).rejects.toThrow(/0 trader cards/);
  });

  it('waits for loading banner to settle before evaluating lobby cards', async () => {
    const { page, ctx } = createFakeCopyTradingPage({
      lobbyMode: 'loading-then-loaded',
      lobbySettleDelayMs: 25,
    });

    const result = await runCopyTrading(page, ctx);
    expect(result).toEqual({ testedTrader: '鎏渊', cleanedUp: true });
  });

  it('passes noWaitAfter: true on back-to-lobby click and cleans up watched trader even when back in lobby (#305)', async () => {
    const { page, ctx, state } = createFakeCopyTradingPage({
      backButtonText: '← 返回带单列表',
      backButtonTestId: 'ct-back-to-list',
    });
    state.hangNavigationWithoutNoWaitAfter = true;

    const result = await runCopyTrading(page, ctx);
    expect(result).toEqual({ testedTrader: '鎏渊', cleanedUp: true });
    expect(state.watched).toBe(false);
    expect(
      state.clickHistory.some((c) => c.id === 'back-btn' && c.opts?.noWaitAfter === true),
    ).toBe(true);
  });

  it('completes cleanup when 取消监控 enters 2-step confirmation (确认移除) (#635)', async () => {
    const { page, ctx, state } = createFakeCopyTradingPage({
      backButtonText: '← 返回带单列表',
      backButtonTestId: 'ct-back-to-list',
    });
    state.twoStepUnwatch = true;
    state.confirmingUnwatch = false;

    const result = await runCopyTrading(page, ctx);
    expect(result).toEqual({ testedTrader: '鎏渊', cleanedUp: true });
    expect(state.watched).toBe(false);
    expect(state.confirmingUnwatch).toBe(false);
    expect(state.clickHistory.some((c) => c.id === 'confirm-unwatch-btn')).toBe(true);
  });
});
