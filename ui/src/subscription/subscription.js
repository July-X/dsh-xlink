// 云端套餐用量：概览卡的「套餐用量」卡与独立「套餐用量」窗口共享的状态、动作
// 与纯展示函数（设置页不设套餐用量卡，逐 provider 的「只查这一个」是概览卡分区
// 标题旁那枚年龄胶囊）。查询、缓存与 keep-last-good 的决策都在
// Rust 侧（subscription.rs）完成——前端只拉取与呈现；进度条配色、倒计时、
// 余额行与收起态摘要文案是纯函数，可被 node --test 直接覆盖。
//
// keep-last-good 在前端显式落地：失败时只写 error、绝不清空 data（Rust 侧
// 缓存同样不写不删），用户看到的数字永远是「上一次成功查询」的结果。
import { reactive, watch } from 'vue';
import { invoke } from '../shell/bridge.js';
import { formatActionError, toastActionError } from '../shell/notify.js';
import { withLoading } from '../shell/loading.js';
import { countdownFullLabel, countdownLabel, relativeAgeCompact, relativeTimeLabel } from '../shell/labels.js';

// 概览卡片摘要的最小请求间隔：与 usage 卡片同款 TTL（后端另有 5 分钟缓存）。
const SUMMARY_TTL_MS = 60_000;

// 每个会话（每次启动外壳）的首次加载强制越过缓存：Rust 侧对 expired 凭据
// 的条目不做自动重试，不强制的话「下次启动发现 key 可用」永远发现不了——
// 一次启动多打三个查询接口，换来隐藏项能自动恢复显示。
let sessionFirstLoad = true;
let codexConsentRevision = 0;

// 本会话内已经弹过「是否隐藏」提示的 provider：不重复打扰；查询成功后
// 清除，之后若再次失败可以再问一次。
const failurePromptAsked = new Set();

/** 该 provider 是否还需要弹「是否隐藏」提示（configured、处于失败态
 * （providerStateText 非 null）、未隐藏、本会话没问过）。 */
export function failurePromptPending(provider) {
  return (
    !!provider &&
    provider.configured === true &&
    providerStateText(provider) !== null &&
    !isProviderHidden(provider.id) &&
    !failurePromptAsked.has(provider.id)
  );
}

/** 记下「已提示过」，用户取消时也不会在本次会话内反复弹。 */
export function markFailurePrompted(id) {
  failurePromptAsked.add(id);
}

// 与 Rust 侧 kind 字段同源的展示配置。
export const PLAN_KIND = 'plan';
export const BALANCE_KIND = 'balance';

export const subscription = reactive({
  codexUsageEnabled: false,
  // 独立窗口 / 手动全量刷新进行中。
  loading: false,
  // 首次加载（还没有任何数据）：卡片先画骨架，而不是把「未配置」当作结论。
  initialLoading: false,
  // 单 provider 刷新进行中的 id 列表（概览卡每个分区标题旁的刷新 icon）。
  refreshingIds: [],
  // 上一次成功拉取的 SubscriptionView；失败时不清空（keep-last-good）。
  data: null,
  // 最近一次失败的用户文案（数组，卡片/窗口内联展示）；成功时置空。
  errors: [],
  loadedAt: 0,
});

// --- 隐藏查不到数据的 provider（提示 → 隐藏 → 成功自动恢复） -----------------
// key 配了但一直查不到数据（key 错误 / 凭据失效）时，概览卡会弹确认框问用户
// 是否隐藏该项；选择存 localStorage（跨启动保留），之后某次查询一旦成功
// （包括下次启动的强制首查）就自动恢复显示并清除记录。
const HIDDEN_STORAGE_KEY = 'dshxlink.subscription.hiddenProviders';
const hiddenProviderIds = reactive(loadHiddenIds());

function loadHiddenIds() {
  try {
    const list = JSON.parse(window.localStorage.getItem(HIDDEN_STORAGE_KEY) || '[]');
    return Array.isArray(list) ? list.filter((id) => typeof id === 'string') : [];
  } catch {
    return [];
  }
}

function persistHiddenIds() {
  try {
    window.localStorage.setItem(HIDDEN_STORAGE_KEY, JSON.stringify([...hiddenProviderIds]));
  } catch {
    // 持久化失败只影响跨启动记忆，会话内的行为不受影响。
  }
}

/** 该 provider 是否被用户选择隐藏（概览卡不再展示、错误横幅不再提及）。 */
export function isProviderHidden(id) {
  return hiddenProviderIds.includes(id);
}

/** 隐藏一个 provider（用户在「查不到数据」提示里确认后调用）。 */
export function hideProvider(id) {
  if (!id || hiddenProviderIds.includes(id)) return;
  hiddenProviderIds.push(id);
  persistHiddenIds();
}

function unhideProvider(id) {
  const at = hiddenProviderIds.indexOf(id);
  if (at < 0) return;
  hiddenProviderIds.splice(at, 1);
  persistHiddenIds();
}

/** 恢复显示全部被用户隐藏的 provider。 */
export function unhideAllProviders() {
  if (!hiddenProviderIds.length) return;
  hiddenProviderIds.splice(0, hiddenProviderIds.length);
  persistHiddenIds();
}

// --- 纯展示函数 ---------------------------------------------------------------

/** 剩余百分比 → 配色档位：≥70 绿 / 40–69.99 橙 / <39.99 红。 */
export function percentLevel(percent) {
  const value = Number(percent);
  if (!Number.isFinite(value) || value < 40) return 'danger';
  if (value < 70) return 'warning';
  return 'ok';
}

/** 币种符号；未知币种退回代码本身。 */
export function currencySymbol(currency) {
  if (currency === 'CNY') return '¥';
  if (currency === 'USD') return '$';
  return currency ? `${currency} ` : '';
}

/**
 * 余额一行的展示数据（DeepSeek `/user/balance` 的 `balance_infos[]` 逐条）：
 * `main` 是总额主行，`detail` 把 `granted_balance`（赠金）与
 * `topped_up_balance`（充值）**分别列出**——三者口径不同（总额含赠金），
 * 只显示总额会让人看不出余额里有多少是会过期的赠金。`tip` 是 hover title，
 * 用等式口径把三者讲清。
 *
 * 金额是接口给的数字字符串，只做「加货币符号 + 裁空白」的透传，**不转浮点
 * 参与任何计算**（与 docs/features/subscription/subscription-usage-design.md 的解析规则一致）；
 * 缺失的分量（接口没给 / 不是字符串）不补零、不猜，明细行直接留空。
 */
export function balanceRow(balance) {
  if (!balance) return null;
  const symbol = currencySymbol(balance.currency);
  const amount = (value) => `${symbol}${(value || '').trim()}`;
  const parts = [
    { label: '赠金', hint: '赠金（未过期）：', value: balance.granted },
    { label: '充值', hint: '充值：', value: balance.topped_up },
  ].filter((part) => typeof part.value === 'string' && part.value.trim());
  const total = amount(balance.total);
  return {
    main: `余额：${total}`,
    detail: parts.map((part) => `${part.label} ${amount(part.value)}`).join(' · '),
    tip: parts.length
      ? `总余额 ${total} ＝ ${parts.map((part) => `${part.hint}${amount(part.value)}`).join(' ＋ ')}`
      : `总余额 ${total}（暂无赠金与充值明细）`,
  };
}

/**
 * 余额类 provider 处于 `is_available === false` 时的提示文案。
 *
 * `is_available` 的含义随 provider 不同：DeepSeek 的 `/user/balance` 说的是
 * 「账户余额不足」，2api.store 的 `/v1/usage` 说的是 `is_active` / `isValid`
 * 为 false（**密钥被停用 / 过期**，余额数字可能还在但已经不能发起调用）。
 * 两处模板共用这一份，避免把「密钥停用」读成「欠费」。
 */
export function unavailableText(provider) {
  if (provider && provider.id === 'api2store') {
    return '密钥已停用或已过期，无法发起调用';
  }
  return '余额不足，无法发起调用';
}

/**
 * 单个 provider 的**完整**错误文案（错误横幅用，含可操作的下一步）；
 * 返回 null 表示无错误。
 */
export function providerStateText(provider) {
  if (!provider) return null;
  if (provider.fetch_error) return provider.fetch_error;
  if (provider.credential_status === 'expired') return provider.error || '授权已失效';
  if (provider.error) return provider.error;
  return null;
}

/**
 * 单个 provider 的**短状态词**（收起态摘要 / 分区内小字标注用，2–6 个字）。
 * 完整的可操作文案只出现在错误横幅，避免「摘要行 / 横幅 / 分区」三处重复
 * 铺满长文案。返回 null 表示正常无状态。
 */
export function providerShortState(provider) {
  if (!provider || !provider.configured) return null;
  if (provider.fetch_error) return '查询失败';
  if (provider.credential_status === 'expired') return '授权失效';
  if (provider.error) return '查询异常';
  if (provider.kind === PLAN_KIND && provider.tiers.length === 0) return '暂无额度数据';
  return null;
}

/** 展开态「查询于 X 前」（完整中文，hover title 用）；从未成功查询时返回 null。 */
export function queriedAtLabel(provider) {
  if (!provider || !provider.queried_at_ms) return null;
  return relativeTimeLabel(provider.queried_at_ms);
}

/** 数据年龄紧凑值（`<1min` / `12min` / `3h`），配刷新 icon 组成胶囊。 */
export function queriedAgeCompact(provider) {
  if (!provider || !provider.queried_at_ms) return null;
  return relativeAgeCompact(provider.queried_at_ms);
}

/**
 * tier 短名 → 独立窗口用的全名（概览卡用短名，两处共用这一张表）。
 *
 * 窗口里原先内联的是三元表达式，每加一个窗口就要在两处各改一次，而漏改的
 * 那处不报任何错、只是把 `1mo` 这样的短名原样显示出来。
 */
const TIER_FULL_NAMES = { '5h': '5 小时限额', '7d': '周限额', '1mo': '月限额' };

export function tierFullName(name) {
  return TIER_FULL_NAMES[name] || name;
}

/**
 * 进度条一条 tier 的展示数据：短名（5h / 7d）、剩余百分比、档位配色与重置倒计时。
 *
 * `percent` 是**剩余**（与进度条宽度、三档配色同口径，不能改），`usedPercent`
 * 是**已用**——厂商自己的界面基本都按已用口径显示（opencode 的界面上就写着
 * `1% used`），概览卡把两个读数都摆出来，用户才能一眼对上，而不是拿「剩余
 * 100%」去比「已用 1%」。两者都按四舍五入后的剩余算，和恒为 100。
 */
export function tierRow(tier, now = Date.now()) {
  if (!tier) return null;
  const name = tier.name === '5h' ? '5h' : tier.name === 'weekly' ? '7d' : tier.name;
  // 无限额度（如 MiniMax 无周限额套餐）：不渲染进度条，以 ♾️ 文本提示。
  if (tier.unlimited) {
    return { name, unlimited: true, percent: null, usedPercent: null, level: 'ok', countdown: null, countdownTitle: null, tip: '无限周额度' };
  }
  const remaining = Number(tier.remaining_percent);
  const percent = Math.round(remaining);
  const usedPercent = Math.max(0, 100 - percent);
  const resetsIn = tier.resets_at_ms ? tier.resets_at_ms - now : null;
  return {
    name,
    unlimited: false,
    percent,
    usedPercent,
    level: percentLevel(remaining),
    // 紧凑倒计时（前置 icon 一起展示）；完整中文描述进 hover title。
    countdown: resetsIn == null ? null : countdownLabel(resetsIn),
    countdownTitle: resetsIn == null ? null : countdownFullLabel(resetsIn),
    // tooltip 双向注明口径（剩余百分比与已用口径相反）。
    tip: `已用 ${usedPercent}% · 剩余 ${percent}%`,
  };
}

/**
 * opencode 的公开容量端点（`/zen/go/v1/usage`）只给**整数**百分比，而且可能比
 * 它自家界面晚一拍：2026-10-13 实测，同一分钟 opencode 自己的用量界面显示
 * weekly `1% used`，端点给的却是 `0`；23 分钟后同一把 Key 再打，端点也变成
 * `1`（四种请求头形状返回逐字节相同，差别只在时间）。所以这一家的数字与它家
 * 界面对不上一个点时，**先看这条，别去改解析**——那是端点的整数截断与更新时机
 * （细节与样张见 docs/features/subscription/subscription-usage-design.md 的
 * opencode 一节）。挂在 tooltip 上是为了让「卡上是 100%、界面写 1%」当场有解释。
 */
const OPENCODE_INTEGER_PERCENT_TIP =
  '服务商仅提供整数百分比，数据可能比官网略有延迟';

/**
 * 一个套餐类 provider 的窗口展示行。
 *
 * **缺席的窗口要占位，不能只是少一行**：OpenAI 的 5 小时窗口可能整个不返回
 * （跨应用共享额度，真机上见过这个返回形状），只画 7d 那一行的话，用户读到
 * 的是「这个套餐只有周窗口」，而不是「服务端这次没给 5h」。`missing` 行显示
 * 「-」，**绝不补成 100%**——那是把「没测到」说成「还很空」。
 *
 * 只对 OpenAI 补占位：MiniMax 无周限额的套餐「7d 缺席」是套餐本身如此，
 * 给它补一句「暂无数据」同样是在编。
 */
// 窗口顺序恒定 5h → 7d → 1mo，缺席占位也落在自己的位置上（2026-11-10 用户
// 截图：Codex 只有 7d 数据时曾把 5h 的「-」排到周窗口下面）。
const TIER_ORDER = ['5h', '7d', '1mo'];
function tierRank(name) {
  const index = TIER_ORDER.indexOf(name);
  return index < 0 ? TIER_ORDER.length : index;
}

export function planTierRows(provider, now = Date.now()) {
  const rows = ((provider && provider.tiers) || []).map((tier) => tierRow(tier, now)).filter(Boolean);
  if (provider && provider.id === 'opencode_go') {
    for (const row of rows) row.tip = `${row.tip}。${OPENCODE_INTEGER_PERCENT_TIP}`;
  }
  if (provider && provider.id === 'openai_codex') {
    for (const name of ['5h', '7d']) {
      if (rows.some((row) => row.name === name)) continue;
      rows.push({ name, missing: true, unlimited: false, percent: null, usedPercent: null, level: 'muted', countdown: null, countdownTitle: null, tip: '服务商暂未提供该周期的额度数据' });
    }
  }
  rows.sort((a, b) => tierRank(a.name) - tierRank(b.name));
  return rows;
}

/**
 * 该 provider 的完整错误文案**不进横幅**，改挂到分区短状态（「查询异常」）的
 * 点击 tooltip 上（2026-10-10 用户要求）：OpenAI 的失败几乎全是「为什么查不到
 * + 下一步怎么开」的长解释（官方 API 限制、Codex 许可指引），每次刷新都顶着
 * 一整条横幅喧宾夺主。横幅留给其它 provider 需要立刻看见的失败。
 */
export function errorLivesInPartitionTip(id) {
  return id === 'openai_codex';
}

/** 从视图收集错误文案（provider 级），供横幅展示；无错误返回空数组。
 * 已被用户隐藏的 provider 不再提及——它们本来就因为「查不到数据」被隐藏，
 * 恢复显示由查询成功自动触发，横幅重复报错只会让隐藏失去意义。错误归属
 * 分区 tooltip 的 provider（[`errorLivesInPartitionTip`]）同样不进横幅，
 * 否则同一段文案两处各显示一遍。 */
export function collectErrors(view) {
  const errors = [];
  for (const provider of (view && view.providers) || []) {
    if (isProviderHidden(provider.id)) continue;
    if (errorLivesInPartitionTip(provider.id)) continue;
    const text = providerStateText(provider);
    if (text) errors.push(`${provider.label}：${text}`);
  }
  return errors;
}

function applyView(data, revision = codexConsentRevision) {
  if (revision !== codexConsentRevision) return;
  if (typeof data?.codex_usage_enabled === 'boolean') {
    if (subscription.codexUsageEnabled !== data.codex_usage_enabled) codexConsentRevision++;
    subscription.codexUsageEnabled = data.codex_usage_enabled;
  }
  subscription.data = data;
  for (const provider of (data && data.providers) || []) {
    // providerStateText 非 null 即「本次失败 / 凭据失效 / 业务错误」；其余
    // 视为查询成功（或 keep-last-good 且未带新错误），自动恢复被隐藏的分区。
    if (providerStateText(provider) === null) {
      unhideProvider(provider.id);
      failurePromptAsked.delete(provider.id);
    }
  }
  subscription.errors = collectErrors(data);
  subscription.loadedAt = Date.now();
}

/**
 * 把单 provider 的视图合并进现有数据（Rust 侧按 provider 查询只返回该
 * provider；其它分区保持 keep-last-good 原样不动）。没有旧数据时整体接管。
 */
function mergeProviderView(data, revision) {
  if (revision !== codexConsentRevision) return;
  const current = subscription.data;
  if (!current) return applyView(data, revision);
  const byId = new Map(current.providers.map((p) => [p.id, p]));
  for (const provider of data.providers) byId.set(provider.id, provider);
  applyView({ ...current, codex_usage_enabled: data.codex_usage_enabled,
    providers: current.providers.map((p) => byId.get(p.id)) }, revision);
}

/** 切换来源时先清掉这一个分区，绝不在等待新查询时展示旧账号数字。 */
function invalidateCodexUsage(enabled) {
  codexConsentRevision++;
  subscription.codexUsageEnabled = enabled;
  unhideProvider('openai_codex');
  failurePromptAsked.delete('openai_codex');
  if (subscription.data) {
    subscription.data = {
      ...subscription.data, codex_usage_enabled: enabled,
      providers: subscription.data.providers.map((p) => p.id !== 'openai_codex' ? p : {
        ...p, label: enabled ? 'Codex 额度' : 'OpenAI', tiers: [], balances: [],
        queried_at_ms: null, error: null, fetch_error: null, credential_status: null,
      }),
    };
    subscription.errors = collectErrors(subscription.data);
  }
  subscription.loadedAt = 0;
}

export async function syncCodexUsageConsent(enabled) {
  if (typeof enabled !== 'boolean') return;
  invalidateCodexUsage(enabled);
  const revision = codexConsentRevision;
  const busy = () => subscription.loading || isProviderRefreshing('openai_codex');
  if (busy()) await new Promise((resolve) => {
    const stop = watch(busy, (active) => { if (!active) { stop(); resolve(); } }, { flush: 'sync' });
  });
  if (revision !== codexConsentRevision) return subscription.data;
  return refreshSubscriptionProvider('openai_codex');
}

/**
 * Codex 额度开关的那句许可说明。
 *
 * **导出成常量而不是各写一份**：概览「套餐用量」把开关放进卡头（设计稿的
 * 位置），说明句因此要由卡片自己渲染在卡头下方一行——而独立套餐用量窗口
 * 仍然由 `CodexUsageConsent` 自己渲染这句。两处各写一遍的话，改了其中一处
 * 就会出现「窗口里说只读、概览里说不写凭据」这种互相打架的许可文案，
 * 而许可文案不同步是**信任问题**，不是排版问题。
 */
export const CODEX_USAGE_CONSENT_TIP =
  '默认关闭。开启后仅读取本机 Codex 登录信息来查询额度，不会修改原登录状态，也不影响工作台账号。';

// --- 服务商标志 ---------------------------------------------------------------

/**
 * provider id → 概览卡分区标题前的厂商标志（`ui/public/` 下的本地矢量）。
 *
 * **为什么必须是本地文件、不是远端 URL**：`tauri.conf.json` 的 `csp` 是 `null`，
 * 远端 `<img>` 出不出网完全取决于用户那台机器，取不到时页面上只剩一块白砖
 * 且没有任何报错（版本面板过去就挂着 `avatars.githubusercontent.com` 的 npm
 * 头像）。素材取自 LobeHub Icons（MIT），来源与许可声明写在每个 SVG 的头部
 * 注释里，改之前先读 `docs/ui/icon-design.md` 的「面板里的第三方标志」。
 *
 * **唯一例外是 2api.store**：它没有公开的矢量标志，官网只有 512×512 的 PNG
 * （公开设置 `site_logo`），所以那份 `2api-logo.svg` 是按官网原图像素测量后
 * 重绘的本地矢量副本（几何 / 配色 / TS 与 SHOP 字形轮廓），来源与商标声明写在
 * 文件头注释里。**不要拿别的图形替代**：图标库里的通用「窗口 / 商店」图标不是
 * 这家的标志。
 *
 * **为什么只有 OpenAI 需要第二个文件**：另三家的品牌色在浅色与暗色两种 chip
 * 底上都够清晰，而 OpenAI 的原文件用 `fill="currentColor"`——经 `<img src>`
 * 引用时没有任何宿主元素可继承，会解析成黑色，在暗色主题的卡片上直接看不见。
 * 纯白版本是 `openai-logo-dark.svg`，由 `OverviewPanel.vue` 的 `html.dark`
 * 规则经 CSS `content` 换图，与侧栏鲸鱼标同一套手法。
 *
 * MiniMax 国内站与国际站共用一个标志，靠卡片标题区分。
 */
export const PROVIDER_LOGOS = {
  antigravity: '/antigravity-logo.svg',
  api2store: '/2api-logo.svg',
  deepseek: '/deepseek-logo.svg',
  minimax_cn: '/minimax-logo.svg',
  minimax_en: '/minimax-logo.svg',
  openai_codex: '/openai-logo.svg',
  opencode_go: '/opencode-logo.svg',
  opendesign: '/opendesign-logo.svg',
  zai_coding_cn: '/zhipu-logo.svg',
};

/** 该 provider 的厂商标志路径；未登记的返回 null（模板据此不画圆形底）。 */
export function providerLogo(id) {
  return PROVIDER_LOGOS[id] || null;
}

export function setCodexUsageEnabled(enabled) {
  return withLoading('codexUsageConsent', async () => {
    const saved = await invoke('set_codex_usage_enabled', { enabled });
    return syncCodexUsageConsent(saved);
  }).catch((e) => toastActionError('设置 Codex 额度查询失败', e, '开关未更改，请重试'));
}

/** 某个 provider 的单分区刷新是否进行中。 */
export function isProviderRefreshing(id) {
  return subscription.refreshingIds.includes(id);
}

// --- 状态动作 ---------------------------------------------------------------

/** 概览卡片：TTL 内复用上次结果。失败只写 errors，不动 data（keep-last-good）。
 * 会话首次加载强制越过缓存（见 sessionFirstLoad）：让「key 修好了」在下一次
 * 启动时就能被发现，被隐藏的分区随之自动恢复。 */
export async function loadSubscriptionSummary() {
  if (subscription.loadedAt && Date.now() - subscription.loadedAt < SUMMARY_TTL_MS) {
    return subscription.data;
  }
  const force = sessionFirstLoad;
  const revision = codexConsentRevision;
  sessionFirstLoad = false;
  // 首次加载可能要打几个云端接口；没有旧数据时先给卡片一个骨架，别让它把
  // 「还没回答」画成「未配置凭据」。
  if (!subscription.data) subscription.initialLoading = true;
  try {
    applyView(await invoke('get_subscription_usage', { provider: null, force }), revision);
  } catch (e) {
    if (revision === codexConsentRevision) subscription.errors = [formatActionError('查询套餐用量失败', e, '已保留上次结果，可点击刷新重试')];
  } finally {
    subscription.initialLoading = false;
  }
  return subscription.data;
}

/** 切换账号后绕过前端 60s TTL 重新读取；Rust 侧按凭据指纹只重查变更的 provider。 */
export async function syncSubscriptionAfterAccountChange() {
  const revision = codexConsentRevision;
  try {
    applyView(await invoke('get_subscription_usage', { provider: null, force: false }), revision);
  } catch (e) {
    if (revision === codexConsentRevision) subscription.errors = [formatActionError('查询套餐用量失败', e, '已保留上次结果，可点击刷新重试')];
  }
  return subscription.data;
}

/**
 * 手动刷新（force 越过 5 分钟缓存）。provider 缺省时刷新全部；
 * 返回本次视图，供调用方（分区刷新 / 概览卡）读取每个 provider 的状态。
 */
export async function refreshSubscription(provider) {
  if (provider) return refreshSubscriptionProvider(provider);
  subscription.loading = true;
  const revision = codexConsentRevision;
  try {
    applyView(
      await invoke('get_subscription_usage', { provider: null, force: true }), revision
    );
  } catch (e) {
    if (revision === codexConsentRevision) subscription.errors = [formatActionError('查询套餐用量失败', e, '已保留上次结果，可点击刷新重试')];
  } finally {
    subscription.loading = false;
  }
  return subscription.data;
}

/**
 * 只刷新指定 provider（概览卡分区标题旁的刷新 icon）：在途去重，失败保留
 * 该分区上次结果并写横幅；成功只合并这一分区的数据，其它分区不动。
 */
export async function refreshSubscriptionProvider(id) {
  if (!id || isProviderRefreshing(id)) return subscription.data;
  subscription.refreshingIds.push(id);
  const revision = codexConsentRevision;
  try {
    mergeProviderView(await invoke('get_subscription_usage', { provider: id, force: true }), revision);
  } catch (e) {
    if (revision === codexConsentRevision) subscription.errors = [formatActionError('查询套餐用量失败', e, '已保留上次结果，可点击刷新重试')];
  } finally {
    subscription.refreshingIds = subscription.refreshingIds.filter((item) => item !== id);
  }
  return subscription.data;
}

/** 概览卡「查看详情」：弹出独立套餐用量窗口（建窗在 Rust 侧新线程完成）。 */
export function openSubscriptionWindow() {
  return withLoading('openSubscriptionWindow', () =>
    invoke('open_subscription_window').catch((e) =>
      toastActionError('打开套餐用量窗口失败', e, '请重试；若持续失败，请到「查看日志」了解详情', 5000)
    )
  );
}

/** 取某个 provider 的视图；尚未拉到数据时返回 null。 */
export function providerView(id) {
  return (subscription.data && subscription.data.providers.find((p) => p.id === id)) || null;
}
