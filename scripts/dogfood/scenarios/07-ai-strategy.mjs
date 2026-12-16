import { DEFAULT_DESKTOP_VIEWPORT, MOBILE_VIEWPORT, setScenarioViewport } from '../lib/cdp.mjs';

export const name = 'ai-strategy';

async function assertNoHorizontalOverflow(page, label) {
  const overflowPx = await page.evaluate(() => {
    const doc = document.documentElement;
    return Math.max(0, doc.scrollWidth - window.innerWidth);
  });
  if (overflowPx > 2) {
    throw new Error(`${label} horizontal overflow detected: ${overflowPx}px`);
  }
  return overflowPx;
}

export async function run(page, ctx) {
  await page.getByRole('button', { name: 'AI 策略', exact: true }).click();
  await page.locator('.as-container').waitFor({ state: 'visible', timeout: 10000 });
  await page
    .getByText('AI 量化回测 · 模拟盘 · 币安 Testnet 自动托管')
    .waitFor({ state: 'visible', timeout: 8000 });

  // Verify zero horizontal overflow on the AI Strategy workspace
  const overflowPx = await assertNoHorizontalOverflow(page, 'AutoStrategyView');

  // Trigger multi-preset backtest comparison and wait for calculation to settle
  const compareBtn = page.getByRole('button', {
    name: /拉取币安实盘 K 线并对比 6 套策略/,
  });
  await compareBtn.waitFor({ state: 'visible', timeout: 8000 });
  await compareBtn.click();

  await page.waitForFunction(
    () => {
      const container = document.querySelector('.as-container');
      if (!container) return false;
      const hasBacktestTable =
        container.querySelectorAll('table thead th').length >= 6 &&
        container.querySelectorAll('table tbody tr').length >= 6;
      const hasAlert = Boolean(container.querySelector('[role="alert"]'));
      return hasBacktestTable || hasAlert;
    },
    null,
    { timeout: 25000 },
  );

  // Verify RiskGuard form & Paper portfolio status remain visible without error alerts
  const alertEl = page.locator('.as-container [role="alert"]').first();
  if (await alertEl.isVisible().catch(() => false)) {
    const errText = await alertEl.innerText().catch(() => '');
    if (errText.trim()) {
      throw new Error(`AutoStrategyView surfaced error alert: ${errText.trim()}`);
    }
  }

  // Verify SVG equity curve rendered when backtest table is present
  const svgCount = await page.locator('.as-container svg').count();
  if (svgCount < 1) {
    throw new Error('AutoStrategyView expected rendered SVG equity curve after backtest comparison');
  }

  // Exercise RiskGuard preset switching (EventDrivenAoying), API drawer toggle, save, and restore
  const presetSelect = page.getByLabel('主执行策略预设');
  await presetSelect.waitFor({ state: 'visible', timeout: 8000 });
  const originalPreset = typeof presetSelect.inputValue === 'function'
    ? await presetSelect.inputValue()
    : 'RegimeAdaptive';
  const apiToggleBtn = page.getByRole('button', { name: /配置 Testnet API 与 AI 过滤|收起 Testnet & AI 密钥配置/ });
  await apiToggleBtn.waitFor({ state: 'visible', timeout: 8000 });
  const saveCfgBtn = page.getByRole('button', { name: '仅保存配置 / 停止托管' });
  await saveCfgBtn.waitFor({ state: 'visible', timeout: 8000 });

  let mainErr = null;
  try {
    await presetSelect.selectOption('EventDrivenAoying');
    await apiToggleBtn.click();
    await apiToggleBtn.click();
    await saveCfgBtn.click();
    await page.getByText(/已保存风控与策略配置/).first().waitFor({ state: 'visible', timeout: 8000 });
  } catch (err) {
    mainErr = err;
    throw err;
  } finally {
    if (originalPreset && originalPreset !== 'EventDrivenAoying') {
      try {
        await presetSelect.selectOption(originalPreset);
        await saveCfgBtn.click();
        await page.getByText(/已保存风控与策略配置/).first().waitFor({ state: 'visible', timeout: 8000 });
      } catch (restoreErr) {
        const msg = `[07-ai-strategy] 恢复默认策略后未检测到保存成功横幅: ${restoreErr instanceof Error ? restoreErr.message : String(restoreErr)}`;
        if (mainErr) {
          console.warn(msg);
        } else {
          throw new Error(msg);
        }
      }
    }
  }

  // Exercise Kill Switch trigger and reset so sandbox ends in a clean un-tripped state
  const killBtn = page.getByRole('button', { name: /紧急一键全平/ });
  await killBtn.waitFor({ state: 'visible', timeout: 5000 });
  await killBtn.click();
  const confirmKillBtn = page.getByRole('button', { name: '确认一键全平' }).first();
  if (await confirmKillBtn.isVisible({ timeout: 1500 }).catch(() => false)) {
    await confirmKillBtn.click();
  }
  await page.getByText('已熔断 (Kill Switch)').waitFor({ state: 'visible', timeout: 8000 });
  const resetStrategyBtn = page.getByRole('button', { name: /重置模拟盘 \/ 解除熔断|解除熔断 \/ 重置基准/ });
  await resetStrategyBtn.waitFor({ state: 'visible', timeout: 8000 });
  await resetStrategyBtn.click();
  const confirmResetBtn = page.getByRole('button', { name: '确认重置' }).first();
  if (await confirmResetBtn.isVisible({ timeout: 1500 }).catch(() => false)) {
    await confirmResetBtn.click();
  }
  await page.getByText(/熔断锁已解除/).first().waitFor({ state: 'visible', timeout: 8000 });

  const rowCount = await page.locator('.as-container table tbody tr').count();
  if (rowCount < 6) {
    throw new Error(`AutoStrategyView expected 6 backtest strategy rows, got ${rowCount}`);
  }

  // Strictly enter On-Chain Meme Radar sub-tab (never silently skip if missing)
  const memeTabBtn = page.getByRole('tab', { name: /链上 P 小将/ });
  await memeTabBtn.waitFor({ state: 'visible', timeout: 8000 });
  await memeTabBtn.click();
  await page.getByText(/链上 P 小将 · 枯坐抓金狗雷达/).first().waitFor({ state: 'visible', timeout: 8000 });
  const memeOverflowPx = await assertNoHorizontalOverflow(page, 'MemeRadarTab');

  // Exercise chain filter buttons and save config feedback
  const solChainBtn = page.getByRole('button', { name: 'Solana', exact: true });
  await solChainBtn.waitFor({ state: 'visible', timeout: 5000 });
  await solChainBtn.click();
  const allChainBtn = page.getByRole('button', { name: /全链/ });
  await allChainBtn.waitFor({ state: 'visible', timeout: 5000 });
  await allChainBtn.click();

  const saveMemeCfgBtn = page.getByRole('button', { name: '保存扫链配置' });
  await saveMemeCfgBtn.waitFor({ state: 'visible', timeout: 5000 });
  await saveMemeCfgBtn.click();
  await page.getByText(/链上 P 小将扫链与风控配置已保存/).first().waitFor({ state: 'visible', timeout: 8000 });

  // Trigger scan_golden_dogs_now and wait until async scan finishes before inspecting alerts/candidates
  const scanNowBtn = page.getByRole('button', { name: '立即扫链', exact: true });
  await scanNowBtn.waitFor({ state: 'visible', timeout: 8000 });
  await scanNowBtn.click();
  await page.waitForFunction(
    () => {
      const container = document.querySelector('.as-container');
      if (!container) return false;
      const btns = Array.from(container.querySelectorAll('button'));
      return !btns.some((b) => b.textContent?.includes('扫链审计中...'));
    },
    null,
    { timeout: 15000 },
  );
  await scanNowBtn.waitFor({ state: 'visible', timeout: 8000 });

  const memeAlertEl = page.locator('.as-container [role="alert"]').first();
  if (await memeAlertEl.isVisible().catch(() => false)) {
    const errText = await memeAlertEl.innerText().catch(() => '');
    if (errText.trim()) {
      throw new Error(`MemeRadarTab surfaced error alert: ${errText.trim()}`);
    }
  }

  const copyCaBtn = page.getByRole('button', { name: /复制 .*CA|复制 CA/ }).first();
  await copyCaBtn.waitFor({ state: 'visible', timeout: 8000 });
  await copyCaBtn.click();

  const snipeBtn = page.getByRole('button', { name: '模拟冲狗' }).first();
  const blockedRugBtn = page.getByRole('button', { name: '高危禁止冲' }).first();
  const anyCandidateBtn = page.getByRole('button', { name: /模拟冲狗|高危禁止冲/ }).first();
  await anyCandidateBtn.waitFor({ state: 'visible', timeout: 10000 });

  const hasBlockedRug = await blockedRugBtn.isVisible().catch(() => false);
  if (hasBlockedRug && !(await blockedRugBtn.isDisabled())) {
    throw new Error('MemeRadarTab honeypot candidate button "高危禁止冲" must remain disabled');
  }

  let snipeExercised = false;
  if (await snipeBtn.isVisible().catch(() => false)) {
    await snipeBtn.click();
    const sellBtn = page.getByRole('button', { name: /立即模拟卖出/ }).first();
    await sellBtn.waitFor({ state: 'visible', timeout: 8000 });
    await sellBtn.click();
    await page.getByText(/已模拟卖出/).first().waitFor({ state: 'visible', timeout: 8000 });
    snipeExercised = true;

    const resetMemeBtn = page.getByRole('button', { name: '重置模拟盘' });
    await resetMemeBtn.waitFor({ state: 'visible', timeout: 5000 });
    await resetMemeBtn.click();
    const confirmMemeResetBtn = page.getByRole('button', { name: '确认重置模拟盘' }).first();
    if (await confirmMemeResetBtn.isVisible({ timeout: 1500 }).catch(() => false)) {
      await confirmMemeResetBtn.click();
    }
    await page.getByText(/链上金狗模拟盘已重置/).first().waitFor({ state: 'visible', timeout: 8000 });
  }

  await ctx.screenshot('07-meme-radar');

  // Verify responsive mobile 390x844 layout on both MemeRadarTab and AutoStrategyView
  let memeMobileOverflowPx = 0;
  let quantMobileOverflowPx = 0;
  try {
    await setScenarioViewport(page, MOBILE_VIEWPORT);
    memeMobileOverflowPx = await assertNoHorizontalOverflow(page, 'MemeRadarTab (mobile 390x844)');
    await scanNowBtn.waitFor({ state: 'visible', timeout: 5000 });

    await page.getByRole('tab', { name: /合约量化/ }).click();
    await page
      .getByText('AI 量化回测 · 模拟盘 · 币安 Testnet 自动托管')
      .waitFor({ state: 'visible', timeout: 8000 });
    quantMobileOverflowPx = await assertNoHorizontalOverflow(page, 'AutoStrategyView (mobile 390x844)');
    await compareBtn.waitFor({ state: 'visible', timeout: 5000 });
  } finally {
    await setScenarioViewport(page, { ...DEFAULT_DESKTOP_VIEWPORT, mobile: false });
  }

  await ctx.screenshot('07-ai-strategy');
  return {
    backtestRows: rowCount,
    overflowPx: Math.max(overflowPx, memeOverflowPx, memeMobileOverflowPx, quantMobileOverflowPx),
    memeVerified: true,
    snipeExercised,
  };
}
