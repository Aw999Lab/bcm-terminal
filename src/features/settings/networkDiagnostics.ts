import type { EndpointHealth, ProxyMode } from '../../bridge/types';

export type NetworkSummaryStatus = 'switching' | 'probing' | 'idle' | 'healthy' | 'fallback' | 'down';

export type NetworkQuickActionKind = 'switch_direct' | 'switch_system' | 'open_custom';

export interface NetworkQuickAction {
  kind: NetworkQuickActionKind;
  label: string;
}

export interface NetworkHealthAnalysis {
  status: NetworkSummaryStatus;
  proxyModeLabel: string;
  proxyModeDetail: string;
  totalCount: number;
  healthyCount: number;
  unhealthyCount: number;
  bestHealthy: EndpointHealth | null;
  hasRegionRestriction: boolean;
  systemProxyMissing: boolean;
  headline: string;
  guidance: string | null;
  quickActions: NetworkQuickAction[];
}

export function getProxyModeShortLabel(proxyMode: ProxyMode): string {
  switch (proxyMode.kind) {
    case 'direct_first_auto':
      return '免梯直连优先';
    case 'system_proxy':
      return '跟随系统代理';
    case 'custom_proxy':
      return '自定义代理';
  }
}

export function redactProxyUrlUserinfo(rawUrl: string): string {
  const trimmed = rawUrl.trim();
  const schemeIdx = trimmed.indexOf('://');
  if (schemeIdx < 0) return trimmed;
  const afterScheme = trimmed.slice(schemeIdx + 3);
  const authorityEndMatch = afterScheme.search(/[/?#]/);
  const authorityEnd = authorityEndMatch < 0 ? afterScheme.length : authorityEndMatch;
  const authority = afterScheme.slice(0, authorityEnd);
  const atIdx = authority.lastIndexOf('@');
  if (atIdx < 0) return trimmed;
  return `${trimmed.slice(0, schemeIdx + 3)}***@${authority.slice(atIdx + 1)}${afterScheme.slice(authorityEnd)}`;
}

export function hasRedactedProxyPlaceholder(rawUrl: string): boolean {
  const trimmed = rawUrl.trim();
  const schemeIdx = trimmed.indexOf('://');
  if (schemeIdx < 0) return false;
  const afterScheme = trimmed.slice(schemeIdx + 3);
  const authorityEndMatch = afterScheme.search(/[/?#]/);
  const authorityEnd = authorityEndMatch < 0 ? afterScheme.length : authorityEndMatch;
  const authority = afterScheme.slice(0, authorityEnd);
  const atIdx = authority.lastIndexOf('@');
  if (atIdx < 0) return false;
  const userinfo = authority.slice(0, atIdx);
  return userinfo === '***' || userinfo === '***:***';
}

export function getProxyModeDetailLabel(proxyMode: ProxyMode): string {
  switch (proxyMode.kind) {
    case 'direct_first_auto':
      return '免梯直连优先';
    case 'system_proxy':
      return '跟随本机系统代理';
    case 'custom_proxy':
      return `自定义代理 (${redactProxyUrlUserinfo(proxyMode.url)})`;
  }
}

function isRegionBlockedError(lastError: string | null): boolean {
  if (!lastError) return false;
  return /\b(?:451|403)\b|地区|防火墙|region or firewall blocked/i.test(lastError);
}

/**
 * Analyzes endpoint probe health alongside the active proxy strategy so both
 * the futures footer status bar and the network drawer share a single source of truth.
 */
export function analyzeNetworkHealth(
  endpoints: EndpointHealth[],
  proxyMode: ProxyMode,
  options?: { probing?: boolean; proxySwitchPending?: boolean },
): NetworkHealthAnalysis {
  const proxyModeLabel = getProxyModeShortLabel(proxyMode);
  const proxyModeDetail = getProxyModeDetailLabel(proxyMode);
  const totalCount = endpoints.length;
  const healthyEndpoints = endpoints.filter((e) => e.healthy);
  const unhealthyEndpoints = endpoints.filter((e) => !e.healthy);
  const healthyCount = healthyEndpoints.length;
  const unhealthyCount = unhealthyEndpoints.length;

  const bestHealthy =
    healthyEndpoints.length > 0
      ? [...healthyEndpoints].sort(
          (a, b) =>
            (a.latency_ms ?? Number.MAX_SAFE_INTEGER) - (b.latency_ms ?? Number.MAX_SAFE_INTEGER),
        )[0]
      : null;

  const hasRegionRestriction = unhealthyEndpoints.some((e) => isRegionBlockedError(e.last_error));
  const systemProxyMissing =
    proxyMode.kind === 'system_proxy' &&
    totalCount > 0 &&
    endpoints.every((e) => !e.via_proxy);

  if (options?.proxySwitchPending) {
    return {
      status: 'switching',
      proxyModeLabel,
      proxyModeDetail,
      totalCount,
      healthyCount,
      unhealthyCount,
      bestHealthy: null,
      hasRegionRestriction: false,
      systemProxyMissing: false,
      headline: `正在切换至「${proxyModeLabel}」并重测全部节点...`,
      guidance: null,
      quickActions: [],
    };
  }

  if (options?.probing) {
    return {
      status: 'probing',
      proxyModeLabel,
      proxyModeDetail,
      totalCount,
      healthyCount,
      unhealthyCount,
      bestHealthy: null,
      hasRegionRestriction: false,
      systemProxyMissing: false,
      headline: `正在检测「${proxyModeLabel}」下的主备节点延迟...`,
      guidance: null,
      quickActions: [],
    };
  }

  const allUnprobedStartup =
    totalCount > 0 &&
    endpoints.every((e) => e.healthy && e.latency_ms === null && !e.last_error);

  if (totalCount === 0 || allUnprobedStartup) {
    return {
      status: 'idle',
      proxyModeLabel,
      proxyModeDetail,
      totalCount,
      healthyCount,
      unhealthyCount,
      bestHealthy: null,
      hasRegionRestriction: false,
      systemProxyMissing: false,
      headline: allUnprobedStartup
        ? `当前策略：${proxyModeDetail}，后台节点测速初始化中（可点击「立即测速」立即检测）`
        : `当前策略：${proxyModeDetail}，点击「立即测速」检测各节点连通性`,
      guidance: null,
      quickActions: [],
    };
  }

  if (healthyCount === 0) {
    let guidance: string;
    let quickActions: NetworkQuickAction[];
    if (proxyMode.kind === 'system_proxy') {
      guidance = systemProxyMissing
        ? '当前「跟随本机系统代理」未检测到已开启的系统代理（或 Android 未配置 Wi-Fi HTTP 代理、仅配 PAC 自动脚本、仅设 HTTP_PROXY 未设 HTTPS_PROXY）。请开启并补全本机代理后重测，或切回「免梯直连优先」/「固定自定义代理地址」。'
        : '当前「跟随本机系统代理」下全部节点不可达（可能代理端口未就绪或出口节点受限）。建议更换新加坡/日本/香港节点后重测，或切回「免梯直连优先」/「固定自定义代理地址」。';
      quickActions = [
        { kind: 'switch_direct', label: '切回免梯直连优先' },
        { kind: 'open_custom', label: '配置自定义代理' },
      ];
    } else if (proxyMode.kind === 'custom_proxy') {
      guidance = `当前自定义代理（${redactProxyUrlUserinfo(proxyMode.url)}）下全部节点不可达，请核对代理软件端口及节点地区，或切换以下策略重试：`;
      quickActions = [
        { kind: 'switch_direct', label: '切回免梯直连优先' },
        { kind: 'switch_system', label: '切换跟随系统代理' },
      ];
    } else {
      guidance =
        '当前「免梯直连优先」下全部节点不可达（直连受阻且未检测到可用系统代理）。建议开启代理软件后切换「跟随本机系统代理」，或配置「固定自定义代理地址」。';
      quickActions = [
        { kind: 'switch_system', label: '切换跟随系统代理' },
        { kind: 'open_custom', label: '配置自定义代理' },
      ];
    }

    return {
      status: 'down',
      proxyModeLabel,
      proxyModeDetail,
      totalCount,
      healthyCount,
      unhealthyCount,
      bestHealthy: null,
      hasRegionRestriction,
      systemProxyMissing,
      headline: `全部节点不可达（0/${totalCount} 可用）· 策略切换建议`,
      guidance,
      quickActions,
    };
  }

  const bestDesc = bestHealthy
    ? `${bestHealthy.base_url}（${bestHealthy.via_proxy ? '代理连通' : '免梯直连'}${bestHealthy.latency_ms !== null ? ` ${bestHealthy.latency_ms} ms` : ''}）`
    : '';

  if (unhealthyCount > 0) {
    let guidance: string;
    let quickActions: NetworkQuickAction[] = [];
    const fellBackToSystemProxy =
      proxyMode.kind === 'direct_first_auto' && healthyEndpoints.some((e) => e.via_proxy);
    if (proxyMode.kind === 'direct_first_auto') {
      if (fellBackToSystemProxy) {
        guidance = hasRegionRestriction
          ? '直连受限，当前已自动借用本机系统代理连通可用域名；但部分节点经当前系统代理出口仍受地区限制（HTTP 451/403），请更换新加坡/日本/香港等非受限地区节点，或配置固定自定义代理。'
          : '直连波动，当前已自动借用本机系统代理连通可用域名；若部分节点仍异常，请更换本机代理节点或配置固定自定义代理。';
        quickActions = [{ kind: 'open_custom', label: '配置自定义代理' }];
      } else {
        guidance = hasRegionRestriction
          ? '部分节点直连受出口地区限制，系统已自动切换至可用备用域名；如需全节点连通或更低延迟，可开启代理（建议新加坡/日本/香港节点）。'
          : '部分节点直连波动，系统已自动切换至可用备用域名；若持续异常，可尝试切换代理模式。';
        quickActions = [
          { kind: 'switch_system', label: '切换跟随系统代理' },
          { kind: 'open_custom', label: '配置自定义代理' },
        ];
      }
    } else if (proxyMode.kind === 'system_proxy' && systemProxyMissing) {
      guidance =
        '当前选择「跟随本机系统代理」，但未检测到已开启的系统代理（macOS / Linux GNOME·KDE 请确认开启「系统代理」或设置 HTTPS_PROXY；Android 仅支持系统 Wi-Fi HTTP 代理，VPN 分流请改用「固定自定义代理地址」），当前已按直连模式探测且部分节点受限；请开启代理软件后重测，或配置「固定自定义代理地址」。';
      quickActions = [
        { kind: 'open_custom', label: '配置自定义代理' },
        { kind: 'switch_direct', label: '切回免梯直连优先' },
      ];
    } else {
      guidance = hasRegionRestriction
        ? '当前代理出口地区对部分币安合约节点受限（HTTP 451/403），备用镜像已接管；如需全节点绿色连通，请更换新加坡/日本/香港等非受限地区节点，或切回「免梯直连优先」重试。'
        : '当前代理下部分节点响应异常，备用域名已接管；如需全节点连通，可尝试更换代理节点或切回「免梯直连优先」。';
      quickActions = [{ kind: 'switch_direct', label: '切回免梯直连优先' }];
    }

    return {
      status: 'fallback',
      proxyModeLabel,
      proxyModeDetail,
      totalCount,
      healthyCount,
      unhealthyCount,
      bestHealthy,
      hasRegionRestriction,
      systemProxyMissing,
      headline: `主备链路已自动回落成功（${healthyCount}/${totalCount} 节点可用）：实时行情与数据不受影响，当前优选 ${bestDesc}`,
      guidance,
      quickActions,
    };
  }

  const directAutoFailoverNote =
    proxyMode.kind === 'direct_first_auto' && bestHealthy?.via_proxy
      ? '直连通道受限，已自动通过本机系统代理稳定连通。'
      : systemProxyMissing
        ? '当前未检测到开启的本机系统代理，已按直连模式探测连通。'
        : null;

  return {
    status: 'healthy',
    proxyModeLabel,
    proxyModeDetail,
    totalCount,
    healthyCount,
    unhealthyCount,
    bestHealthy,
    hasRegionRestriction: false,
    systemProxyMissing,
    headline: `主备链路正常（${healthyCount}/${totalCount} 节点连通）：当前优选 ${bestDesc}`,
    guidance: directAutoFailoverNote,
    quickActions: [],
  };
}
