const CLOSE_REASON_MAP: Record<string, string> = {
  StopLoss: '触发硬止损平仓',
  TakeProfit: '触发止盈平仓',
  KillSwitch: '紧急全平熔断',
  TimeStop: '持仓超时平仓',
  TrailingStop: '移动止盈平仓',
  SignalReverse: '反向信号平仓',
  ManualClose: '手动平仓落袋',
  PrincipalOut2x: '翻倍出本留利润',
  Liquidation: '触发强平结算',
};

/** Normalize raw/English strategy or meme close reasons into user-friendly Simplified Chinese. */
export function formatCloseReasonZh(reason: string | null | undefined): string {
  const trimmed = (reason ?? '').trim();
  if (!trimmed) return '已平仓';
  if (CLOSE_REASON_MAP[trimmed]) return CLOSE_REASON_MAP[trimmed];
  return trimmed.replace(/\bTestnet\b/g, '测试网 (Testnet)');
}
