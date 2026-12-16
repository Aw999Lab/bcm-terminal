import type { ProxyMode } from './types';

const CHANNEL_LABEL_ZH: Record<string, string> = {
  FeishuWebhook: '飞书卡片',
  WechatPushPlus: 'PushPlus 微信',
  WechatWxPusher: 'WxPusher 微信',
  VoicePhonePushPlus: 'PushPlus 语音电话',
  VoicePhoneMiaotixing: '喵提醒语音电话',
  NtfyPush: 'ntfy 安卓免费强提醒',
  Popup: '本机置顶弹窗',
  TTS: '语音播报',
};

const FIELD_LABEL_ZH: Record<string, string> = {
  feishu_webhook_url: '飞书 Webhook 地址',
  feishu_webhook: '飞书 Webhook',
  pushplus_token: 'PushPlus Token',
  wxpusher_app_token: 'WxPusher AppToken',
  wxpusher_uid: 'WxPusher UID',
  miaotixing_id: '喵提醒 ID',
  ntfy_topic_url: 'ntfy 安卓频道',
  coinglass_api_key: 'CoinGlass API Key',
  binance_readonly_api_key: 'Binance 只读 API Key',
  binance_readonly_api_secret: 'Binance 只读 API Secret',
  binance_testnet_api_key: 'Testnet API Key',
  binance_testnet_api_secret: 'Testnet API Secret',
  ai_filter_api_key: 'AI 过滤密钥',
};

/** Maps internal Rust `ChannelKind` / legacy channel identifiers into readable Chinese names. */
export function formatChannelLabelZh(channel: string): string {
  const trimmed = channel.trim();
  return CHANNEL_LABEL_ZH[trimmed] ?? trimmed;
}

/** Formats stored alert delivery channels, distinguishing disabled-popup local logs from active popup delivery. */
export function formatDeliveredChannelsZh(channels: string[], popupEnabled: boolean): string {
  if (!channels || channels.length === 0) {
    return popupEnabled ? '本机置顶弹窗' : '仅本地记录（弹窗已关闭）';
  }
  return channels.map(formatChannelLabelZh).join('、');
}

function replaceChannelAndFieldTokens(text: string): string {
  let out = text;
  for (const [key, label] of Object.entries(CHANNEL_LABEL_ZH)) {
    if (out.includes(key)) {
      out = out.replaceAll(key, label);
    }
  }
  for (const [key, label] of Object.entries(FIELD_LABEL_ZH)) {
    if (out.includes(key)) {
      out = out.replaceAll(key, label);
    }
  }
  return out;
}

/**
 * Redacts embedded URL userinfo (`scheme://user:pass@host`) and local Windows/Unix filesystem paths
 * before surfacing error text in the UI or ErrorBoundary.
 */
export function sanitizeUiErrorText(raw: string): string {
  let out = raw.replace(/([a-z][a-z0-9+.-]*:\/\/)([^/\s?#@：，（）【】]+@)/gi, '$1***@');
  out = out.replace(
    /(^|[\s"'`(\[{=:：，（）【】、])(?:file:\/\/\/?)?(?:\\\\\?\\)?[a-z]:(?:\\|\/)[^\s"'`<>|*?()\[\]{},;：，（）【】]+/gi,
    '$1[本地路径已脱敏]',
  );
  out = out.replace(
    /(^|[\s"'`(\[{=:：，（）【】、])(?:file:\/\/)?\/(?:Users|home|data|tmp|var|private)\/[^\s"'`<>()\[\]{},;：，（）【】]+/gi,
    '$1[本地路径已脱敏]',
  );
  return out;
}

export type ErrorSourceKind = 'binance' | 'github' | 'onchain' | 'notify' | 'generic';

/**
 * Translates raw English transport/endpoint/notification/updater errors into actionable
 * Simplified Chinese guidance while preserving already-localized Chinese messages.
 */
export function formatUserErrorZh(
  err: unknown,
  options?: {
    proxyMode?: ProxyMode;
    symbol?: string;
    inNetworkDrawer?: boolean;
    viaProxyFallback?: boolean;
    source?: ErrorSourceKind;
  },
): string {
  const raw = (err instanceof Error ? err.message : String(err ?? ''))
    .replace(/^Error:\s*/i, '')
    .trim();
  if (!raw) {
    return '操作失败，请稍后重试';
  }

  const normalized = sanitizeUiErrorText(replaceChannelAndFieldTokens(raw));
  const lower = normalized.toLowerCase();
  const usingProxy =
    options?.proxyMode?.kind === 'system_proxy' ||
    options?.proxyMode?.kind === 'custom_proxy';

  const isTestnetError =
    normalized.startsWith('Testnet 连通失败:') ||
    normalized.startsWith('Testnet 连通失败：') ||
    normalized.startsWith('Testnet 请求失败:') ||
    normalized.startsWith('Testnet 请求失败：') ||
    normalized.startsWith('Testnet 校时请求失败:') ||
    normalized.startsWith('Testnet 校时请求失败：') ||
    normalized.startsWith('Testnet 校时响应解析失败:') ||
    normalized.startsWith('Testnet 校时响应解析失败：') ||
    normalized.startsWith('Testnet 校时 HTTP ');
  const isCoinGlassError = normalized.startsWith('CoinGlass ');

  const inferredSource: ErrorSourceKind =
    options?.source ??
    (options?.symbol ||
    normalized.includes('90801003') ||
    /(?:binance|币安|fapi|bapi)/i.test(normalized)
      ? 'binance'
      : /(?:github|download request failed|release json|updater)/i.test(normalized)
        ? 'github'
        : /(?:dexscreener|geckoterminal|onchain|jupiter|birdeye|链上|金狗)/i.test(normalized)
          ? 'onchain'
          : /(?:feishu|飞书|pushplus|wxpusher|ntfy|miaotixing|喵提醒|通知服务|webhook)/i.test(
                normalized,
              )
            ? 'notify'
            : 'generic');

  if (
    normalized.startsWith('系统仅配置了 PAC') ||
    normalized.startsWith('仅检测到 HTTP_PROXY') ||
    normalized.startsWith('未检测到系统代理')
  ) {
    return normalized;
  }

  if (
    !isTestnetError &&
    (normalized.includes('-1121') ||
      lower.includes('invalid symbol') ||
      normalized.includes('未找到合约') ||
      normalized.includes('未找到该合约'))
  ) {
    if (normalized.includes('未找到合约') && normalized.includes('请检查合约代码')) {
      return normalized;
    }
    const symLabel = options?.symbol ? `合约 ${options.symbol}` : '该合约';
    return `未找到${symLabel}（合约交易对无效 -1121），请检查合约代码（如补全 USDT 或 1000 前缀）`;
  }

  if (lower.includes('all endpoints failed') || normalized.includes('全部币安节点均不可用')) {
    const hasRegionRestriction =
      /\b(?:451|403)\b|地区|防火墙|region or firewall blocked/i.test(normalized);
    if (usingProxy) {
      return hasRegionRestriction
        ? '当前代理下全部币安节点均不可用（含地区限制 HTTP 451/403），请更换新加坡/日本/香港等非受限地区节点、检查代理端口，或切回「免梯直连优先」重试'
        : '当前代理下全部币安节点均不可用，请更换非受限地区节点、检查代理端口，或切回「免梯直连优先」重试';
    }
    if (options?.viaProxyFallback) {
      return hasRegionRestriction
        ? '直连受限且借用的系统代理出口同样受地区限制（HTTP 451/403），请更换新加坡/日本/香港等非受限地区节点或配置固定自定义代理'
        : '直连与当前系统代理回落通道均不可用，请检查代理节点或配置固定自定义代理后重试';
    }
    if (options?.inNetworkDrawer) {
      return hasRegionRestriction
        ? '全部币安节点均不可用（含地区或防火墙限制 HTTP 451/403），请在上方切换「跟随本机系统代理」或配置「固定自定义代理地址」（建议新加坡/日本/香港节点）'
        : '全部币安节点均不可用，请在上方切换「跟随本机系统代理」或配置「固定自定义代理地址」后重测';
    }
    return hasRegionRestriction
      ? '全部币安节点均不可用（含地区或防火墙限制 HTTP 451/403），请在「免梯网络」开启系统/自定义代理（建议新加坡/日本/香港等非受限节点）或稍后重试'
      : '全部币安节点均不可用，请在「免梯网络」开启系统/自定义代理或稍后重试';
  }

  const has403 =
    /\bHTTP(?:\/[\d.]+)?\s*403\b/i.test(normalized) ||
    /\b403\s+Forbidden\b/i.test(normalized) ||
    /\b(?:status|code)\s*[:=]?\s*403\b/i.test(normalized) ||
    /^403$/i.test(normalized);
  if (!isTestnetError && !isCoinGlassError && has403) {
    if (inferredSource === 'github') {
      return 'GitHub 更新服务访问受限（HTTP 403），可在「免梯网络」开启代理或稍后重试';
    }
    if (inferredSource === 'onchain') {
      return '链上数据接口访问受限（HTTP 403），请切换代理节点或稍后重试';
    }
    if (inferredSource === 'notify') {
      return '通知服务鉴权或权限受限（HTTP 403），请核对 Webhook 或令牌配置';
    }
  }

  const regionMatch =
    !isTestnetError && !isCoinGlassError
      ? (normalized.match(/region or firewall blocked:\s*HTTP\s*(\d+)/i) ??
        normalized.match(/当前节点受地区或防火墙限制（HTTP\s*(\d+)）/) ??
        normalized.match(/\bHTTP(?:\/[\d.]+)?\s*(451|403)\b/i) ??
        normalized.match(/\b(?:status|code)\s*[:=]?\s*(451|403)\b/i) ??
        normalized.match(/\b(403)\s+Forbidden\b/i) ??
        normalized.match(/\b(451)\s+Unavailable/i) ??
        normalized.match(/^(451|403)$/i))
      : null;
  if (regionMatch) {
    const code = regionMatch[1];
    if (usingProxy) {
      return `当前代理出口地区受币安合约限制（HTTP ${code}），请更换新加坡/日本/香港等非受限地区节点，或切回「免梯直连优先」重试`;
    }
    if (options?.viaProxyFallback) {
      return `直连受限且当前借用的系统代理出口同样受币安合约限制（HTTP ${code}），请在代理软件切换至新加坡/日本/香港等非受限节点，或配置固定自定义代理`;
    }
    if (options?.inNetworkDrawer) {
      return `当前节点受地区或防火墙限制（HTTP ${code}）：出口所在地区受限，系统已自动切换备用域名；如需全节点连通，请在上方开启系统代理或配置自定义代理（建议新加坡/日本/香港等非受限节点）`;
    }
    return `当前节点受地区或防火墙限制（HTTP ${code}）：出口所在地区受限，系统将自动切换备用域名，或可在「免梯网络」开启系统/自定义代理（建议新加坡/日本/香港等非受限节点）`;
  }

  if (
    !isTestnetError &&
    !isCoinGlassError &&
    (lower.includes('ip banned') ||
      /\bhttp(?:\/[\d.]+)?\s*418\b/i.test(normalized) ||
      /\b(?:status|code|error)\s*[:=]?\s*418\b/i.test(normalized) ||
      /^418(?:\s|$|[:：,，.。])/i.test(normalized) ||
      /\b418\s*(?:i'?m a teapot|teapot|ip\s*ban|banned)/i.test(normalized))
  ) {
    if (
      normalized.includes('冷却封禁') ||
      normalized.includes('临时冷却') ||
      normalized.includes('冷却中')
    ) {
      return normalized;
    }
    return '当前出口 IP 触发币安冷却封禁（HTTP 418），请等待冷却结束或切换代理节点';
  }

  if (
    !isTestnetError &&
    !isCoinGlassError &&
    (lower.includes('rate limited') ||
      lower.includes('too many requests') ||
      /\bhttp(?:\/[\d.]+)?\s*429\b/i.test(normalized) ||
      /\b(?:status|code|error)\s*[:=]?\s*429\b/i.test(normalized) ||
      /^429(?:\s|$|[:：,，.。])/i.test(normalized) ||
      /\b429\s*(?:too many|rate\s*limit)/i.test(normalized) ||
      normalized.includes('90801003'))
  ) {
    if (
      normalized.includes('请求过于频繁') ||
      normalized.includes('触发限流') ||
      normalized.includes('限流')
    ) {
      return normalized;
    }
    if (inferredSource === 'github') {
      return 'GitHub 接口请求过于频繁（HTTP 429），请稍后再试';
    }
    if (inferredSource === 'onchain') {
      return '链上行情接口请求过于频繁（HTTP 429），请稍后重试';
    }
    if (inferredSource === 'notify') {
      return '通知服务请求过于频繁（HTTP 429），请稍后重试';
    }
    if (inferredSource === 'binance') {
      return '币安接口请求过于频繁，系统将自动退避重试';
    }
    return '接口请求过于频繁（HTTP 429），系统将自动退避重试';
  }

  if (lower.includes('binance business busy') || normalized.includes('11012005')) {
    if (normalized.includes('服务繁忙')) {
      return normalized;
    }
    return '币安服务繁忙，系统将自动重试';
  }

  if (
    normalized.includes('-1021') ||
    lower.includes('outside of the recvwindow') ||
    normalized.includes('本机系统时间与币安服务器偏差过大')
  ) {
    return '本机系统时间与币安服务器偏差过大（错误码 -1021），请在系统设置中开启自动同步时间后重试';
  }

  if (normalized.includes('请先配置只读 Binance API Key 与 Secret')) {
    return '请先配置只读 Binance API Key 与 Secret';
  }

  if (lower.includes('binance api auth or permission error')) {
    return '币安 API 鉴权或权限失败，请核对只读 API Key/Secret 及合约读取权限或 IP 白名单';
  }

  if (normalized.startsWith('接口返回数据异常：')) {
    const inner = normalized.replace(/^接口返回数据异常：/, '').trim();
    const innerLower = inner.toLowerCase();
    if (innerLower.includes('invalid portfolio_id')) {
      return '带单员 Portfolio ID 格式无效，仅支持 1–64 位字母、数字、下划线或连字符（常见为 15 位以上纯数字）';
    }
    if (
      innerLower.includes('lead-portfolio/detail failed') ||
      innerLower.includes('missing portfolio detail data')
    ) {
      return '未找到该带单员项目详情或项目已下线，请核对带单 ID 是否正确';
    }
    if (innerLower.includes('unsupported kline interval')) {
      return '不支持的 K 线时间周期，请切换 1m/5m/15m/1h/4h/1d 后重试';
    }
    if (innerLower.includes('invalid contract symbol')) {
      return '合约交易对格式无效，请输入如 BTCUSDT 的字母数字合约代码';
    }
    if (innerLower.includes('no valid klines returned')) {
      return '未获取到有效 K 线行情数据，请稍后重试或切换代理节点';
    }
    if (innerLower.includes('empty order book returned')) {
      return '当前盘口深度返回为空，请稍后重试或切换代理节点';
    }
    if (innerLower.includes('invalid square post_id')) {
      return '广场帖子 ID 格式无效，无法读取详情';
    }
    if (
      innerLower.includes('missing data.') ||
      innerLower.includes('missing data array') ||
      innerLower.includes('expected array from') ||
      innerLower.includes('expected servertime from') ||
      innerLower.includes('expected symbols array from') ||
      innerLower.includes('empty symbol specs in') ||
      innerLower.includes('missing premiumindex snapshot') ||
      innerLower.includes('no valid tickers returned')
    ) {
      return '币安接口返回数据结构异常（缺少必要字段），请稍后重试或切换代理节点';
    }
    if (inner.includes('-2015') || inner.includes('-2014') || inner.includes('-1022')) {
      return 'API Key、密钥签名或 IP 白名单权限校验失败，请核对配置与合约权限';
    }
    if (
      inner.includes('响应格式不是合法 JSON') ||
      innerLower.includes('expected value at line')
    ) {
      return '接口返回非预期数据格式（可能受网络劫持或节点异常影响），请稍后重试或切换代理节点';
    }
    if (innerLower.includes('operation timed out') || innerLower.includes('timed out') || innerLower.includes('timeout')) {
      return '网络请求超时，请检查本机网络或切换代理节点';
    }
    if (innerLower.includes('returned success=false') || innerLower.includes('failed (')) {
      return '币安接口返回业务异常，请稍后重试或核对输入内容';
    }
    if (innerLower.includes('http 400')) {
      const hasRedacted = inner.includes('***@') || inner.includes('[本地路径已脱敏]');
      if (hasRedacted) {
        return `请求参数不被接口接受（${inner}），请检查输入内容是否合法`;
      }
      const codeMatch = inner.match(/错误码\s*(-?\d+)/) ?? inner.match(/code\s*=\s*(-?\d+)/i);
      return codeMatch
        ? `请求参数不被接口接受（错误码 ${codeMatch[1]}），请检查输入内容是否合法`
        : '请求参数不被接口接受，请检查输入内容是否合法';
    }
  }

  if (
    normalized.startsWith('Testnet 校时请求失败:') ||
    normalized.startsWith('Testnet 校时请求失败：')
  ) {
    const inner = normalized.replace(/^Testnet 校时请求失败[:：]\s*/, '').trim();
    const translated = formatUserErrorZh(inner, options);
    return translated !== inner
      ? `Testnet 校时请求失败：${translated}`
      : 'Testnet 校时请求失败，请检查本机网络或代理配置';
  }

  if (normalized.startsWith('Testnet 校时 HTTP ')) {
    const status = normalized.match(/HTTP\s+(\d{3})/i)?.[1];
    return status
      ? `Testnet 校时服务异常（HTTP ${status}），请稍后重试`
      : 'Testnet 校时服务异常，请稍后重试';
  }

  if (
    normalized.startsWith('Testnet 校时响应解析失败:') ||
    normalized.startsWith('Testnet 校时响应解析失败：')
  ) {
    return 'Testnet 校时响应格式异常，请稍后重试或检查代理节点';
  }

  if (normalized.startsWith('Testnet 请求失败:') || normalized.startsWith('Testnet 请求失败：')) {
    const inner = normalized.replace(/^Testnet 请求失败[:：]\s*/, '').trim();
    const innerLower = inner.toLowerCase();
    if (inner.includes('-1121') || innerLower.includes('invalid symbol')) {
      return 'Testnet 合约交易对无效（错误码 -1121），请检查标的拼写（如 BTCUSDT）';
    }
    if (inner.includes('-2015') || inner.includes('-2014') || inner.includes('-1022')) {
      return 'Testnet API Key、密钥签名或 IP 白名单权限校验失败，请核对配置与合约权限';
    }
    if (innerLower.includes('operation timed out') || innerLower.includes('timed out') || innerLower.includes('timeout')) {
      return '网络请求超时，请检查本机网络或切换代理节点';
    }
    if (innerLower.includes('http 400')) {
      return 'Testnet 请求参数不被接口接受，请检查输入内容或下单参数是否合法';
    }
    return `Testnet 请求失败：${formatUserErrorZh(inner, options)}`;
  }

  if (lower.includes('custom proxy url must not be empty')) {
    return '自定义代理地址不能为空，请填写 http://、https://、socks5:// 或 socks5h:// 开头的代理地址';
  }

  if (lower.includes('custom proxy url must start with')) {
    return '自定义代理地址必须以 http://、https://、socks5:// 或 socks5h:// 开头';
  }

  if (lower.includes('invalid custom proxy url')) {
    return '自定义代理地址格式无效，请核对端口与协议格式';
  }

  if (lower.includes('empty response body from notification provider')) {
    return '通知服务返回空响应，请稍后重试或核对密钥是否有效';
  }

  if (lower.includes('provider response missing expected status code field')) {
    return '通知服务响应缺少状态码字段，请核对接口地址或密钥配置';
  }

  const mustNotBeEmptyMatch = normalized.match(/^(.+?)\s+must not be empty$/i);
  if (mustNotBeEmptyMatch) {
    return `${mustNotBeEmptyMatch[1].trim()} 不能为空，请先填写并保存配置`;
  }

  const mustStartWithMatch = normalized.match(/^(.+?)\s+must start with\s+(.+)$/i);
  if (mustStartWithMatch) {
    return `${mustStartWithMatch[1].trim()} 格式无效，请以 ${mustStartWithMatch[2].trim()} 开头`;
  }

  if (lower.includes('sqlite operation failed')) {
    return '本地数据库读写失败，请检查磁盘权限或重启客户端后重试';
  }

  if (lower.includes('json serialization failed')) {
    return '本地配置数据格式序列化失败，请重试';
  }

  if (
    lower.includes('failed to encrypt secret') ||
    lower.includes('failed to decrypt stored secret')
  ) {
    return '本机密钥加密或解密失败，请重新输入并保存对应密钥';
  }

  if (lower.includes('unsupported secret key')) {
    return '不支持的密钥配置项，请更新客户端后重试';
  }

  if (lower.includes('aborted direct pass after proxy became preferred')) {
    return '直连通道响应过慢，已切换至代理通道';
  }

  if (normalized.startsWith('Testnet 连通失败:') || normalized.startsWith('Testnet 连通失败：')) {
    const inner = normalized.replace(/^Testnet 连通失败[:：]\s*/, '').trim();
    const innerLower = inner.toLowerCase();
    if (
      innerLower.includes('error sending request') ||
      innerLower.includes('timeout') ||
      innerLower.includes('timed out') ||
      innerLower.includes('dns error') ||
      innerLower.includes('error trying to connect')
    ) {
      return 'Testnet 连通失败：无法连接到币安测试网，请检查网络或代理设置';
    }
    if (inner.includes('-1121') || innerLower.includes('invalid symbol')) {
      return 'Testnet 连通失败：合约交易对无效（-1121），请检查标的拼写';
    }
    const httpMatch = inner.match(/testnet\s+http\s+(\d{3})/i);
    if (httpMatch) {
      const status = httpMatch[1];
      const codeMatch = inner.match(/code\s*=\s*(-?\d+)/i) ?? inner.match(/\((-?\d{4})\)/);
      const codeSuffix = codeMatch ? `，错误码 ${codeMatch[1]}` : '';
      if (
        status === '401' ||
        status === '403' ||
        inner.includes('-2015') ||
        inner.includes('-2014') ||
        inner.includes('-1022')
      ) {
        return `Testnet 连通失败（HTTP ${status}${codeSuffix}）：请核对测试网 API Key/Secret 与权限配置`;
      }
      if (status === '429') {
        return `Testnet 连通失败（HTTP 429${codeSuffix}）：请求过于频繁，请稍后重试`;
      }
      return `Testnet 连通失败（HTTP ${status}${codeSuffix}）：请核对测试网 API Key/Secret 与参数配置`;
    }
    return `Testnet 连通失败：${formatUserErrorZh(inner, options)}`;
  }

  if (normalized.startsWith('CoinGlass ')) {
    const cgHttpMatch = normalized.match(/HTTP\s+(\d{3})/i);
    if (cgHttpMatch) {
      const status = cgHttpMatch[1];
      if (status === '401' || status === '403') {
        return `CoinGlass 接口鉴权失败（HTTP ${status}），请核对 CoinGlass API Key 是否有效`;
      }
      if (status === '429') {
        return 'CoinGlass 接口请求过于频繁或额度已耗尽（HTTP 429），请稍后重试';
      }
      return `CoinGlass 接口返回异常（HTTP ${status}），请稍后重试`;
    }
    if (lower.includes('error sending request') || lower.includes('timed out') || lower.includes('timeout')) {
      return 'CoinGlass 网络请求超时或连接失败，请检查本机网络或代理配置';
    }
    if (
      normalized.includes('响应解析失败') ||
      normalized.includes('响应格式异常') ||
      lower.includes('error decoding response body') ||
      lower.includes('expected value at line')
    ) {
      return 'CoinGlass 接口返回了异常数据格式，请稍后重试';
    }
    if (normalized.includes('返回异常')) {
      const codeMatch = normalized.match(/code\s*=\s*([^\s)]+)/i);
      const codeVal = codeMatch?.[1];
      return codeVal && codeVal !== '<missing>' && codeVal !== '未知'
        ? `CoinGlass 接口返回业务异常（状态码 ${codeVal}），请核对 API Key 或配额`
        : 'CoinGlass 接口返回业务异常，请核对 API Key 或配额';
    }
    if (
      normalized.startsWith('CoinGlass 请求失败:') ||
      normalized.startsWith('CoinGlass 请求失败：')
    ) {
      const inner = normalized.replace(/^CoinGlass 请求失败[:：]\s*/, '').trim();
      const translated = formatUserErrorZh(inner, options);
      return translated !== inner
        ? `CoinGlass 网络请求失败：${translated}`
        : 'CoinGlass 网络请求失败，请检查本机网络或代理配置';
    }
  }

  if (
    lower.includes('error decoding response body') ||
    lower.includes('expected value at line') ||
    normalized.includes('响应读取失败') ||
    normalized.includes('响应解析失败')
  ) {
    return '接口响应读取或解析失败（可能受网络波动或节点异常影响），请稍后重试';
  }

  if (normalized.startsWith('打开系统浏览器失败')) {
    return '打开系统浏览器失败，请检查系统默认浏览器设置或手动复制链接打开';
  }

  if (lower.includes('network transport error') || normalized.startsWith('网络传输异常：')) {
    const inner = normalized.startsWith('网络传输异常：')
      ? normalized.slice('网络传输异常：'.length).trim()
      : normalized.replace(/^.*?network transport error[:：]?\s*/i, '').trim();
    const innerLower = inner.toLowerCase();
    if (innerLower.includes('dns error') || innerLower.includes('error trying to connect')) {
      return usingProxy
        ? '无法解析或连接到币安服务器，请检查本地代理节点或切回直连后重试'
        : '无法解析或连接到币安服务器，请检查本机网络或开启代理后重试';
    }
    if (inner && inner !== normalized && inner.length < normalized.length) {
      const innerTranslated = formatUserErrorZh(inner, options);
      if (innerTranslated !== inner) {
        return innerTranslated;
      }
    }
    return usingProxy
      ? '网络传输异常，请检查本地代理端口或切回直连后重试'
      : '网络传输异常，请检查本机网络或开启代理后重试';
  }

  if (
    lower.includes('failed to fetch dynamically imported module') ||
    lower.includes('importing a module script failed') ||
    lower.includes('chunkloaderror') ||
    /loading (?:css )?chunk\b.*\bfailed/i.test(normalized) ||
    lower.includes('unable to preload css')
  ) {
    return '页面模块加载失败（弱网或版本资源更新中），请点击「重试恢复」或刷新页面';
  }

  if (
    lower.includes('timeout') ||
    lower.includes('timed out') ||
    lower.includes('etimedout') ||
    lower.includes('err_connection_timed_out') ||
    lower.includes('deadline has elapsed') ||
    lower.includes('did not properly respond after a period of time') ||
    /\bos error 10060\b/i.test(normalized) ||
    /\boffline\b/i.test(normalized) ||
    lower.includes('err_internet_disconnected') ||
    lower.includes('err_network_changed') ||
    lower.includes('connection refused') ||
    lower.includes('econnrefused') ||
    lower.includes('err_connection_refused') ||
    lower.includes('target machine actively refused it') ||
    /\bos error 10061\b/i.test(normalized) ||
    lower.includes('connection reset') ||
    lower.includes('econnreset') ||
    lower.includes('err_connection_reset') ||
    lower.includes('err_connection_aborted') ||
    lower.includes('err_connection_closed') ||
    lower.includes('forcibly closed by the remote host') ||
    /\bos error 10054\b/i.test(normalized) ||
    lower.includes('broken pipe') ||
    lower.includes('epipe') ||
    lower.includes('unexpected eof') ||
    lower.includes('dns error') ||
    lower.includes('enotfound') ||
    lower.includes('eai_again') ||
    lower.includes('err_name_not_resolved') ||
    lower.includes('failed to lookup address') ||
    lower.includes('no such host') ||
    lower.includes('socks') ||
    lower.includes('proxy connect') ||
    lower.includes('proxy error') ||
    lower.includes('error connecting to proxy') ||
    lower.includes('err_proxy_connection_failed') ||
    lower.includes('ws proxy') ||
    lower.includes('tunnel') ||
    /\bhttp\s*407\b/i.test(normalized) ||
    lower.includes('proxy authentication') ||
    lower.includes('tls') ||
    lower.includes('certificate') ||
    lower.includes('ssl') ||
    /\bhttp\s*(500|502|503|504)\b/i.test(normalized) ||
    lower.includes('bad gateway') ||
    lower.includes('service unavailable') ||
    lower.includes('gateway timeout') ||
    lower.includes('error trying to connect') ||
    lower.includes('error sending request') ||
    lower.includes('ws connect failed') ||
    lower.includes('network is unreachable') ||
    lower.includes('host is unreachable') ||
    lower.includes('ehostunreach') ||
    lower.includes('enetunreach') ||
    lower.includes('err_address_unreachable') ||
    lower.includes('err_failed') ||
    lower.includes('failed to fetch') ||
    lower.includes('networkerror when attempting to fetch resource') ||
    lower.includes('load failed') ||
    lower.includes('fetch failed') ||
    lower.includes('direct ws connect failed') ||
    lower.includes('could not fetch a valid release json')
  ) {
    if (lower.includes('release json')) {
      return '无法获取有效的版本更新清单，可在「免梯网络」配置代理后重试';
    }
    if (/\boffline\b/i.test(normalized) || lower.includes('err_internet_disconnected')) {
      return '当前网络离线，请检查网络连接或开启代理后重试';
    }
    if (lower.includes('err_network_changed')) {
      return '网络连接发生切换或波动，请稍后重试';
    }
    if (
      lower.includes('socks') ||
      lower.includes('proxy connect') ||
      lower.includes('proxy error') ||
      lower.includes('error connecting to proxy') ||
      lower.includes('err_proxy_connection_failed') ||
      lower.includes('ws proxy') ||
      lower.includes('tunnel') ||
      /\bhttp\s*407\b/i.test(normalized) ||
      lower.includes('proxy authentication')
    ) {
      return '代理连接或握手失败，请检查「免梯网络」中的代理端口/节点，或切回「免梯直连优先」重试';
    }
    if (
      lower.includes('timeout') ||
      lower.includes('timed out') ||
      lower.includes('etimedout') ||
      lower.includes('err_connection_timed_out') ||
      lower.includes('deadline has elapsed') ||
      lower.includes('did not properly respond after a period of time') ||
      /\bos error 10060\b/i.test(normalized)
    ) {
      return usingProxy
        ? '网络请求超时，请检查本地代理端口、切换代理节点或切回「免梯直连优先」后重试'
        : '网络请求超时，请检查本机网络或在「免梯网络」开启代理后重试';
    }
    if (
      lower.includes('dns error') ||
      lower.includes('enotfound') ||
      lower.includes('eai_again') ||
      lower.includes('err_name_not_resolved') ||
      lower.includes('failed to lookup address') ||
      lower.includes('no such host')
    ) {
      return usingProxy
        ? '域名解析失败，请检查代理节点状态或切回「免梯直连优先」后重试'
        : '域名解析失败，请检查本机网络 DNS 或在「免梯网络」开启代理后重试';
    }
    if (lower.includes('tls') || lower.includes('certificate') || lower.includes('ssl')) {
      return '安全连接 (TLS) 握手异常，请核对本机时间或更换代理节点后重试';
    }
    if (
      lower.includes('connection reset') ||
      lower.includes('econnreset') ||
      lower.includes('err_connection_reset') ||
      lower.includes('err_connection_aborted') ||
      lower.includes('err_connection_closed') ||
      lower.includes('forcibly closed by the remote host') ||
      /\bos error 10054\b/i.test(normalized) ||
      lower.includes('broken pipe') ||
      lower.includes('epipe') ||
      lower.includes('unexpected eof')
    ) {
      return usingProxy
        ? '网络连接意外中断，请检查本地代理节点稳定性或切回直连重试'
        : '网络连接意外中断，请检查本机网络或在「免梯网络」开启代理后重试';
    }
    if (
      /\bhttp\s*(500|502|503|504)\b/i.test(normalized) ||
      lower.includes('bad gateway') ||
      lower.includes('service unavailable') ||
      lower.includes('gateway timeout')
    ) {
      return '服务端暂时异常（HTTP 5xx），请稍后重试或切换代理节点';
    }
    if (
      lower.includes('failed to fetch') ||
      lower.includes('networkerror when attempting to fetch resource') ||
      lower.includes('load failed') ||
      lower.includes('fetch failed')
    ) {
      return usingProxy
        ? '网络请求失败，请检查本地代理连接或切回「免梯直连优先」后重试'
        : '网络请求失败，请检查本机网络连接或在「免梯网络」开启代理后重试';
    }
    return usingProxy
      ? '无法建立网络连接，请检查「免梯网络」代理端口或切回直连后重试'
      : '无法建立网络连接，请检查代理或防火墙设置后重试';
  }

  return normalized;
}
