// 会话顶栏「token 剩余用量」条与悬浮详情窗共享的纯展示模型。
// 复用 subscription.js 的窗口/余额/状态口径，不直接发起 IPC 或读写 DOM。
import {
  BALANCE_KIND,
  PLAN_KIND,
  balanceRow,
  currencySymbol,
  isProviderHidden,
  planTierRows,
  providerLogo,
  providerShortState,
  providerStateText,
  queriedAgeCompact,
  queriedAtLabel,
  tierFullName,
  unavailableText,
} from './subscription.js';

export const SUBSCRIPTION_ACCOUNT_POOL = Object.freeze({
  openai_codex: Object.freeze({ poolKey: 'chatgpt', switchProvider: 'chatgpt', guardKey: null }),
  opencode_go: Object.freeze({ poolKey: 'opencode', switchProvider: 'opencode', guardKey: 'usageGuard' }),
  minimax_cn: Object.freeze({ poolKey: 'minimaxCn', switchProvider: 'minimax_cn', guardKey: 'minimaxCnUsageGuard' }),
});

const SWITCH_REASON_LABELS = {
  'quota-switched': '额度用尽，已自动切换',
  'no-other-account': '无其他可用账号',
  'all-paused': '其余账号已暂停自动切换',
  'all-cooling-down': '其余账号均在冷却中',
  'all-reauth-required': '其余账号需要重新登录',
  'credential-conflict': '凭据冲突，已暂停自动切换',
  'switch-failed': '切换账号失败，保留原账号',
  'state-save-failed': '状态保存失败，切换未完成',
  'usage-threshold-switched': '用量达到阈值，已提前切换',
};

export function subscriptionProviderForSwitchProvider(switchProvider) {
  if (switchProvider === 'chatgpt') return 'openai_codex';
  if (switchProvider === 'opencode') return 'opencode_go';
  if (switchProvider === 'minimax_cn') return 'minimax_cn';
  return null;
}

export function formatCooldownCompact(untilMs, now = Date.now()) {
  const diff = Math.max(0, Number(untilMs) - now);
  const mins = Math.ceil(diff / 60_000);
  if (mins >= 60) {
    const h = Math.floor(mins / 60);
    const m = mins % 60;
    return m > 0 ? `${h}h ${m}m` : `${h}h`;
  }
  return `${Math.max(1, mins)}m`;
}

function accountDisplayName(item, isChatgpt) {
  if (isChatgpt) return item.alias || item.email || 'ChatGPT 账号';
  return item.label || item.maskedKey || 'API Key 账号';
}

function accountSecondaryText(item, isChatgpt) {
  if (isChatgpt) return item.alias && item.email ? item.email : '';
  return item.maskedKey || '';
}

export function guardThresholdForTier(tierName, guard) {
  if (!guard || !guard.enabled) return null;
  if (tierName === '5h' && Number.isInteger(guard.fiveHourPercent)) return guard.fiveHourPercent;
  if (tierName === '7d' && Number.isInteger(guard.sevenDayPercent)) return guard.sevenDayPercent;
  return null;
}

export function compactTierLabel(tierName) {
  const raw = String(tierName || '').trim();
  if (!raw) return '';
  return raw
    .replace(/^Claude\/GPT\b/i, 'C/G')
    .replace(/^Gemini\b/i, 'Gem');
}

function tierSlideTone(tier, accountContext) {
  if (accountContext?.conflict) return 'danger';
  if (tier.unlimited) return 'normal';
  if (!Number.isFinite(tier.percent)) return 'muted';
  if (tier.percent < 20) return 'danger';
  const nearGuard = Boolean(
    accountContext?.autoSwitchEnabled &&
    tier.guardRemainingThreshold != null &&
    tier.percent <= tier.guardRemainingThreshold + 10,
  );
  if (tier.percent < 40 || nearGuard) return 'warning';
  return 'normal';
}

export function buildProviderAccountContext(providerId, accountsState, now = Date.now()) {
  const mapping = SUBSCRIPTION_ACCOUNT_POOL[providerId];
  if (!mapping || !accountsState) return null;
  const section = accountsState[mapping.poolKey];
  if (!section) return null;
  const rawAccounts = Array.isArray(section.accounts) ? section.accounts : [];
  const isChatgpt = mapping.switchProvider === 'chatgpt';
  const guard = mapping.guardKey && accountsState[mapping.guardKey]
    ? {
        enabled: accountsState[mapping.guardKey].enabled === true,
        fiveHourPercent: Number.isInteger(accountsState[mapping.guardKey].fiveHourPercent)
          ? accountsState[mapping.guardKey].fiveHourPercent
          : 80,
        sevenDayPercent: Number.isInteger(accountsState[mapping.guardKey].sevenDayPercent)
          ? accountsState[mapping.guardKey].sevenDayPercent
          : 80,
      }
    : null;

  const accounts = rawAccounts.map((item) => {
    const coolingDown = Boolean(item.cooldownUntil && Number(item.cooldownUntil) > now);
    return {
      id: item.id,
      name: accountDisplayName(item, isChatgpt),
      secondary: accountSecondaryText(item, isChatgpt),
      active: Boolean(item.active),
      paused: Boolean(item.paused),
      reauthRequired: Boolean(item.reauthRequired),
      coolingDown,
      cooldownText: coolingDown ? formatCooldownCompact(item.cooldownUntil, now) : '',
    };
  });

  const activeAccount = accounts.find((item) => item.active) || null;
  const availableCount = accounts.filter((item) => !item.paused && !item.coolingDown && !item.reauthRequired).length;
  const coolingCount = accounts.filter((item) => item.coolingDown).length;
  const rawLast = accountsState.lastResult;
  const lastSwitch = rawLast && rawLast.provider === mapping.switchProvider
    ? {
        at: rawLast.at || 0,
        reason: rawLast.reason || '',
        reasonLabel: SWITCH_REASON_LABELS[rawLast.reason] || rawLast.reason || '状态更新',
        isSwitch: rawLast.reason === 'quota-switched' || rawLast.reason === 'usage-threshold-switched',
      }
    : null;

  return {
    poolProvider: mapping.switchProvider,
    autoSwitchEnabled: Boolean(accountsState.enabled),
    usageGuard: guard,
    conflict: section.conflict || null,
    readError: section.readError || null,
    totalCount: accounts.length,
    availableCount,
    coolingCount,
    activeAccount,
    accounts,
    lastSwitch,
  };
}

function balanceSummary(provider) {
  const first = Array.isArray(provider.balances) ? provider.balances[0] : null;
  if (!first) return null;
  const total = typeof first.total === 'string' ? first.total.trim() : '';
  if (!total) return null;
  return `${currencySymbol(first.currency)}${total}`;
}

function computePlanSummary(tiers, stateText, accountContext) {
  const numeric = tiers.filter((tier) => !tier.unlimited && !tier.missing && Number.isFinite(tier.percent));
  if (numeric.length > 0) {
    const minPercent = Math.min(...numeric.map((tier) => tier.percent));
    const nearGuard = Boolean(
      accountContext?.autoSwitchEnabled &&
      numeric.some((tier) => {
        if (tier.guardRemainingThreshold == null) return false;
        return tier.percent <= tier.guardRemainingThreshold + 10;
      }),
    );
    let tone = 'normal';
    if (minPercent < 20) tone = 'danger';
    else if (minPercent < 40 || nearGuard) tone = 'warning';
    return { text: `${minPercent}%`, tone, minPercent };
  }
  if (tiers.some((tier) => tier.unlimited)) {
    return { text: '∞', tone: 'normal', minPercent: null };
  }
  if (stateText) {
    return { text: '!', tone: 'danger', minPercent: null };
  }
  return { text: '-', tone: 'muted', minPercent: null };
}

function resetText(tier) {
  if (!tier.countdown) return '-';
  if (tier.countdown === '已重置') return '即将重置';
  return `${tier.countdown} 后重置`;
}

function mapPlanTiers(providerId, rawTiers, effectiveGuard, now) {
  return planTierRows({ id: providerId, tiers: rawTiers || [] }, now).map((tier) => {
    const usedGuardPercent = guardThresholdForTier(tier.name, effectiveGuard);
    const guardRemainingThreshold = usedGuardPercent == null ? null : Math.max(0, 100 - usedGuardPercent);
    return {
      name: tier.name,
      fullName: tierFullName(tier.name),
      unlimited: Boolean(tier.unlimited),
      missing: Boolean(tier.missing),
      percent: tier.percent,
      usedPercent: tier.usedPercent,
      level: tier.level,
      countdown: tier.countdown,
      countdownTitle: tier.countdownTitle,
      resetLabel: resetText(tier),
      tip: tier.tip,
      guardUsedPercent: usedGuardPercent,
      guardRemainingThreshold,
    };
  });
}

export function formatAccountQuotaInline(providerId, account, now = Date.now()) {
  if (!account || account.fetch_error || account.error) return '';
  const rows = planTierRows({ id: providerId, tiers: account.tiers || [] }, now);
  return rows
    .filter((tier) => !tier.missing)
    .map((tier) => (tier.unlimited ? `${tier.name === '7d' ? '周' : tier.name}无限` : `${tier.name} 已用 ${tier.usedPercent}%`))
    .join(' · ');
}

export function formatProviderQuotaInline(provider, now = Date.now()) {
  if (!provider || !provider.configured || providerStateText(provider)) return '';
  if (provider.kind === PLAN_KIND) {
    const rows = planTierRows(provider, now);
    const parts = rows
      .filter((tier) => !tier.missing)
      .map((tier) => {
        if (tier.unlimited) return `${tier.name === '7d' ? '周' : tier.name}无限`;
        return `${tier.name} 已用 ${tier.usedPercent}%`;
      });
    return parts.join(' · ');
  }
  if (provider.kind === BALANCE_KIND) {
    return balanceSummary(provider) || '';
  }
  return '';
}

export function buildSessionQuotaItems(subscriptionData, accountsState, now = Date.now()) {
  const providers = ((subscriptionData && subscriptionData.providers) || [])
    .filter((provider) => provider && provider.configured && !isProviderHidden(provider.id));
  const hasBothMinimax =
    providers.some((provider) => provider.id === 'minimax_cn') &&
    providers.some((provider) => provider.id === 'minimax_en');

  return providers.map((provider) => {
    const stateText = providerStateText(provider);
    const shortState = providerShortState(provider);
    const accountContext = buildProviderAccountContext(provider.id, accountsState, now);
    const effectiveGuard = accountContext?.autoSwitchEnabled ? accountContext.usageGuard : null;

    const topLevelTiers = provider.kind === PLAN_KIND
      ? mapPlanTiers(provider.id, provider.tiers, effectiveGuard, now)
      : [];

    const rawPoolQuotas =
      provider.kind === PLAN_KIND && Array.isArray(provider.accounts) && provider.accounts.length >= 2
        ? provider.accounts
        : [];

    const accountQuotas = rawPoolQuotas.map((acct) => {
      const meta = accountContext?.accounts?.find((entry) => entry.id === acct.id) || null;
      const tiers = mapPlanTiers(provider.id, acct.tiers, effectiveGuard, now);
      const errorText = acct.fetch_error || acct.error || null;
      const acctShortState = acct.fetch_error
        ? '查询失败'
        : acct.error
          ? '查询异常'
          : tiers.length === 0
            ? '暂无额度数据'
            : null;
      return {
        id: acct.id,
        label: acct.label,
        secondary: meta?.secondary || '',
        active: Boolean(acct.active),
        paused: Boolean(meta?.paused),
        reauthRequired: Boolean(meta?.reauthRequired),
        coolingDown: Boolean(meta?.coolingDown),
        cooldownText: meta?.cooldownText || '',
        errorText,
        shortState: acctShortState,
        tiers,
      };
    });

    const activePoolQuota = accountQuotas.find((acct) => acct.active) || null;
    const tiers = activePoolQuota?.tiers?.length ? activePoolQuota.tiers : topLevelTiers;

    const balances = provider.kind === BALANCE_KIND
      ? (provider.balances || []).map((balance) => {
          const row = balanceRow(balance);
          if (!row) return null;
          const [label, ...rest] = row.main.split('：');
          return {
            label,
            total: rest.join('：'),
            detail: row.detail,
            tip: row.tip,
          };
        }).filter(Boolean)
      : [];

    let summaryText = '-';
    let summaryTone = 'muted';
    if (provider.kind === PLAN_KIND) {
      const planSummary = computePlanSummary(tiers, stateText, accountContext);
      summaryText = planSummary.text;
      summaryTone = planSummary.tone;
    } else if (provider.kind === BALANCE_KIND) {
      const amount = balanceSummary(provider);
      if (amount) {
        summaryText = amount;
        summaryTone = provider.is_available === false ? 'danger' : 'normal';
      } else if (stateText) {
        summaryText = '!';
        summaryTone = 'danger';
      }
    }

    if (accountContext?.conflict) {
      summaryTone = 'danger';
    }

    const regionTag = hasBothMinimax
      ? (provider.id === 'minimax_cn' ? 'CN' : provider.id === 'minimax_en' ? 'EN' : '')
      : '';
    const hasWarning = Boolean(
      stateText ||
      provider.is_available === false ||
      accountContext?.conflict ||
      summaryTone === 'danger',
    );
    const hasAutoSwitch = Boolean(accountContext?.autoSwitchEnabled && accountContext.totalCount > 1);

    let slides;
    if (provider.kind === PLAN_KIND) {
      const valid = tiers.filter((tier) => !tier.missing && (tier.unlimited || Number.isFinite(tier.percent)));
      if (valid.length >= 2) {
        slides = valid.map((tier) => ({
          key: tier.name,
          label: compactTierLabel(tier.name),
          fullLabel: tier.name,
          value: tier.unlimited ? '∞' : `${tier.percent}%`,
          tone: tierSlideTone(tier, accountContext),
        }));
      } else {
        slides = [{ key: 'summary', label: '', fullLabel: '', value: summaryText, tone: summaryTone }];
      }
    } else if (balances.length >= 2) {
      slides = balances.map((b, i) => ({
        key: `${b.label}-${i}`,
        label: b.label,
        fullLabel: b.label,
        value: b.total,
        tone: summaryTone,
      }));
    } else {
      slides = [{ key: 'summary', label: '', fullLabel: '', value: summaryText, tone: summaryTone }];
    }

    return {
      id: provider.id,
      label: provider.label,
      kind: provider.kind,
      logo: providerLogo(provider.id),
      regionTag,
      summaryText,
      summaryTone,
      slides,
      hasWarning,
      hasAutoSwitch,
      shortState,
      stateText,
      isAvailable: provider.is_available !== false,
      unavailableMessage: provider.is_available === false ? unavailableText(provider) : '',
      queriedAt: queriedAtLabel(provider),
      queriedCompact: queriedAgeCompact(provider),
      tiers,
      balances,
      accountContext,
      accountQuotas,
    };
  });
}
