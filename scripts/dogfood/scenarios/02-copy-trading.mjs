export const name = 'copy-trading';

const BACK_TO_LOBBY_NAME_RE = /^←\s*(?:返回带单列表|项目的列表|返回大厅)$/;

export function getBackToLobbyButton(page) {
  const testIdBtn = page.locator('button[data-testid="ct-back-to-list"]');
  const roleBtn = page.getByRole('button', { name: BACK_TO_LOBBY_NAME_RE });
  return typeof testIdBtn.or === 'function' ? testIdBtn.or(roleBtn).first() : roleBtn.first();
}

export async function ensureCopyLobbyReady(page) {
  const lobbyTabRole = page.getByRole('tab', { name: '全部公域项目' });
  const lobbyBtnRole = page.getByRole('button', { name: '全部公域项目' });
  const lobbyTabBtn =
    typeof lobbyTabRole.or === 'function' ? lobbyTabRole.or(lobbyBtnRole).first() : lobbyBtnRole;
  const backBtn = getBackToLobbyButton(page);
  if (typeof lobbyTabBtn.or === 'function') {
    await lobbyTabBtn.or(backBtn).first().waitFor({ state: 'visible', timeout: 10000 });
  }
  if (!(await lobbyTabBtn.isVisible().catch(() => false))) {
    if (await backBtn.isVisible().catch(() => false)) {
      await backBtn.click({ noWaitAfter: true });
      await lobbyTabBtn.waitFor({ state: 'visible', timeout: 10000 });
    }
  }
  await lobbyTabBtn.click({ noWaitAfter: true });
}

export async function waitForCopyLobbySettled(page) {
  await page.waitForFunction(
    () => {
      const ct = document.querySelector('.ct-container');
      if (!ct) return false;
      const text = ct.textContent || '';
      if (text.includes('大厅加载异常：')) return true;
      const refreshBtn = ct.querySelector('.ct-refresh-btn');
      const stillLoading =
        Boolean(ct.querySelector('.ct-loading-banner')) ||
        text.includes('正在加载带单员榜单...') ||
        text.includes('正在同步最新公域带单榜单...') ||
        Boolean(
          refreshBtn &&
            (refreshBtn.hasAttribute('disabled') || refreshBtn.textContent?.includes('刷新中...')),
        );
      if (stillLoading) return false;
      return Boolean(ct.querySelector('.ct-card')) || text.includes('未查询到符合筛选条件的带单项目');
    },
    null,
    { timeout: 20000 },
  );

  const lobbyText = await page.locator('.ct-container').innerText().catch(() => '');
  if (lobbyText.includes('大厅加载异常：')) {
    throw new Error(`Copy Trading lobby failed to load: ${lobbyText.slice(0, 300)}`);
  }

  const cardCount = await page.locator('.ct-card').count();
  if (cardCount === 0) {
    throw new Error('Copy Trading lobby rendered 0 trader cards');
  }
  await page.locator('.ct-card').first().waitFor({ state: 'visible', timeout: 5000 });
}

export async function run(page, ctx) {
  await page.bringToFront().catch(() => { /* best-effort window focus */ });
  const copyNavBtn = page.getByRole('button', { name: '跟单交易', exact: true });
  await copyNavBtn.waitFor({ state: 'visible', timeout: 10000 });
  await copyNavBtn.click();
  await page.locator('.ct-container').waitFor({ state: 'visible', timeout: 10000 });

  // Ensure we're on the public lobby tab (recovering if a prior failure left detail view open)
  await ensureCopyLobbyReady(page);
  await waitForCopyLobbySettled(page);

  // Pick a trader that is NOT already watched by the user so we can clean up safely
  const targetNickname = await page.evaluate(() => {
    const cards = Array.from(document.querySelectorAll('.ct-card'));
    for (const card of cards) {
      if (!card.textContent?.includes('● 监控中')) {
        const nick = card.querySelector('div[style*="font-size: 15px"]')?.textContent?.trim();
        if (nick) return nick;
      }
    }
    return null;
  });

  if (!targetNickname) {
    throw new Error('Could not find an unwatched public trader card in Copy Trading lobby');
  }

  let addedWatch = false;
  try {
    await page.locator('.ct-card', { hasText: targetNickname }).first().click();
    // Wait for LeadTraderDetailView to load (or fail fast if backend error banner renders)
    await Promise.race([
      page.getByText('项目表现').waitFor({ state: 'visible', timeout: 20000 }),
      page
        .locator('.ct-container', { hasText: /获取带单主页失败：/ })
        .waitFor({ state: 'visible', timeout: 20000 })
        .then(async () => {
          const msg = await page.locator('.ct-container').innerText();
          throw new Error(msg.slice(0, 400));
        }),
    ]);

    // Use StandardSilent ("观察池") so phone_call_enabled is false (zero risk of accidental phone alert)
    const watchBtn = page.getByRole('button', { name: '观察池', exact: true });
    await watchBtn.waitFor({ state: 'visible', timeout: 5000 });
    await watchBtn.click();
    addedWatch = true;

    await page.getByRole('button', { name: '取消监控', exact: true }).waitFor({ state: 'visible', timeout: 8000 });

    // Verify timeline/positions tabs in detail view
    const timelineBtn = page.locator('.ct-container button', { hasText: /操作时间线|时间线/ }).first();
    if (await timelineBtn.isVisible().catch(() => false)) {
      await timelineBtn.click();
    }

    await ctx.screenshot('02-copy-trading-detail');

    // Return to lobby and confirm trader appears in "我的监控"
    await getBackToLobbyButton(page).click({ noWaitAfter: true });
    const watchedTabRole = page.getByRole('tab', { name: /我的监控/ });
    const watchedBtnRole = page.getByRole('button', { name: /我的监控/ });
    const watchedTabBtn =
      typeof watchedTabRole.or === 'function' ? watchedTabRole.or(watchedBtnRole).first() : watchedBtnRole;
    await watchedTabBtn.waitFor({ state: 'visible', timeout: 10000 });
    await watchedTabBtn.click({ noWaitAfter: true });
    await page.locator('.ct-container table tbody tr', { hasText: targetNickname }).first().waitFor({
      state: 'visible',
      timeout: 8000,
    });
    await ctx.screenshot('02-copy-trading-watched');
  } finally {
    if (addedWatch) {
      // Strictly clean up the temporary watched trader without touching user's existing list
      const removeBtn = page.getByRole('button', { name: '取消监控', exact: true });
      if (!(await removeBtn.isVisible().catch(() => false))) {
        let watchedRowLink = page.locator('.ct-container table tbody tr', { hasText: targetNickname }).first();
        if (!(await watchedRowLink.isVisible().catch(() => false))) {
          const watchedTabRole = page.getByRole('tab', { name: /我的监控/ });
          const watchedBtnRole = page.getByRole('button', { name: /我的监控/ });
          const watchedTabBtn =
            typeof watchedTabRole.or === 'function'
              ? watchedTabRole.or(watchedBtnRole).first()
              : watchedBtnRole;
          if (await watchedTabBtn.isVisible().catch(() => false)) {
            await watchedTabBtn.click({ noWaitAfter: true }).catch((cleanupErr) => {
              console.warn(`[copy-trading] Cleanup switch to watched tab failed: ${cleanupErr instanceof Error ? cleanupErr.message : String(cleanupErr)}`);
            });
          }
          watchedRowLink = page.locator('.ct-container table tbody tr', { hasText: targetNickname }).first();
        }
        if (await watchedRowLink.isVisible().catch(() => false)) {
          await watchedRowLink.getByRole('button', { name: '穿透详情与时间线' }).click({ noWaitAfter: true });
          await removeBtn.waitFor({ state: 'visible', timeout: 10000 });
        }
      }
      if (await removeBtn.isVisible().catch(() => false)) {
        await removeBtn.click({ noWaitAfter: true });
        const confirmRemoveBtn = page.getByRole('button', { name: /确认移除|确认取消监控/ }).first();
        if (await confirmRemoveBtn.isVisible({ timeout: 1500 }).catch(() => false)) {
          await confirmRemoveBtn.click({ noWaitAfter: true });
        }
        await page.getByRole('button', { name: '观察池', exact: true }).waitFor({ state: 'visible', timeout: 8000 });
      }
      const backBtn = getBackToLobbyButton(page);
      if (await backBtn.isVisible().catch(() => false)) {
        await backBtn.click({ noWaitAfter: true });
      }
    }
  }

  return { testedTrader: targetNickname, cleanedUp: true };
}
