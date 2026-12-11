/**
 * 记忆库里「可能是同一条的不同说法」的前端启发式。
 *
 * ## 为什么在 UI 侧算
 *
 * 跨进程去重（`src-tauri/src/memory/duplicates.rs`）只认正文精确指纹：判「意思一样、写法
 * 不同」需要模型比对，而模型只在提取那一次拿到 6 条相关记忆，跨会话的复述照样会漏。
 * 本机 36 条记忆里已经出现 4 组近义重复（同一会话 67 分钟内生成 3 条「暗色主题方案 B」），
 * 而列表本来就把整份库读到了前端（`memory_list` 一次给全）：在已加载的数据上算一遍，
 * 不用新接口、不改库、不动跨进程判据。
 *
 * ## 纪律
 *
 * 1. **只提示，不合并、不删除**：误判的代价只是多一个提示；自动删会让用户写下的东西
 *    静默消失（与 `duplicates.rs` 拒收近似重复同一条理由）。
 * 2. **同范围才比**：项目记忆只在同一项目里比，通用偏好只与通用偏好比——把两个项目的
 *    同一条约定标成重复，比漏报更糟。
 * 3. **阈值按真实数据标定**：标题 3-gram Dice ≥ 0.45，或标题中等相似（≥ 0.25）且关键词
 *    2-gram Dice ≥ 0.6。用 2026-11-15 本机 36 条记忆回放：暗色主题 3 条、MiniMax 手写体
 *    2 条命中；「判定不了的问题」那对只共享一句套话前缀，抓到它会连带 6 对误报，故不追。
 *    不相关对（「多内核 UI 总原则」vs「任务通知」等）不误报。
 *
 * @module xlink-memory/similar
 */

/** 标题字符 3-gram Dice 直接命中。 */
export const SIMILAR_TITLE = 0.45;
/** 标题低于这个值就不再靠关键词兜底：太不像的两个标题，关键词撞上也不是同一件事。 */
export const SIMILAR_TITLE_FLOOR = 0.25;
/** 关键词字符 2-gram Dice。关键词是模型挑出来的词，短，所以用 2-gram。 */
export const SIMILAR_KEYWORDS = 0.6;

/** 归一化：小写、去掉空白与标点（「方案 B」与「方案B」要算同一个词）。 */
export function normalizeText(text) {
  return String(text ?? '').toLowerCase().replace(/[\s\p{P}]/gu, '');
}

/** 字符 n-gram 集合。 */
function grams(text, n) {
  const chars = [...normalizeText(text)];
  const set = new Set();
  for (let index = 0; index + n <= chars.length; index += 1) {
    set.add(chars.slice(index, index + n).join(''));
  }
  return set;
}

/** 两个 n-gram 集合的 Dice：交集的两倍 / 两边大小之和。空集合给 0。 */
function diceSets(left, right) {
  if (!left.size || !right.size) return 0;
  let shared = 0;
  for (const gram of left) {
    if (right.has(gram)) shared += 1;
  }
  return (2 * shared) / (left.size + right.size);
}

/** Dice 系数：交集的两倍 / 两边大小之和。空串或过短的文本给 0。 */
export function dice(a, b, n = 3) {
  return diceSets(grams(a, n), grams(b, n));
}

/**
 * 每条记忆的比较素材：标题 3-gram 与关键词 2-gram，各算一次。
 *
 * 两两比较时**不再重算** n-gram：1000 条是 50 万对，每对重算一次集合就是
 * 上千万次字符串切片，面板会卡住十几秒。
 */
function profile(row) {
  return {
    title: grams(row.title, 3),
    keywords: grams((row.keywords || []).join(','), 2),
  };
}

/** 按已算好的素材判一对是不是同一条的不同说法。 */
function similarByProfile(left, right) {
  const title = diceSets(left.title, right.title);
  if (title >= SIMILAR_TITLE) return true;
  if (title < SIMILAR_TITLE_FLOOR) return false;
  return diceSets(left.keywords, right.keywords) >= SIMILAR_KEYWORDS;
}

/** 与 `query.rs::scope_matches_fields` 同一套可见性：通用只对通用，项目按 id 或路径。 */
function sameScope(left, right) {
  if (left.scope === 'general' || right.scope === 'general') {
    return left.scope === right.scope;
  }
  return Boolean(
    (left.workspace_id && left.workspace_id === right.workspace_id) ||
      (left.workspace_path && right.workspace_path && left.workspace_path === right.workspace_path)
  );
}

/** 只有生效中的普通记忆参与：交接 / 经验是另一张表，停用的不该被劝删。 */
function comparable(row) {
  return Boolean(
    row &&
      row.id &&
      row.state === 'accepted' &&
      (row.kind ?? 'memory') === 'memory'
  );
}

/**
 * 两条记忆看起来是不是同一条的不同说法。
 *
 * @param {object} left - 一条记忆（`memory_list` 的行）。
 * @param {object} right - 另一条。
 * @returns {boolean}
 */
export function looksSimilar(left, right) {
  if (!comparable(left) || !comparable(right) || left.id === right.id) return false;
  if (!sameScope(left, right)) return false;
  return similarByProfile(profile(left), profile(right));
}

/**
 * 与这条相似的其它记忆（保持传入顺序）。
 *
 * @param {object} record - 当前这条。
 * @param {object[]} records - 整份库（未筛选的那份）。
 * @returns {object[]}
 */
export function similarPeers(record, records) {
  return (Array.isArray(records) ? records : []).filter((row) => looksSimilar(record, row));
}

/**
 * 一次建好相似邻接表（行 id -> 与它相似的行 id 列表）。
 *
 * 面板里「每行几条相似」与「整理分组」问的是同一个两两比较：以前各建一遍，
 * 1000 条时白跑两次 50 万对，主线程冻结十几秒。现在只建一次，两处吃同一份；
 * 比较用的 n-gram 也每条只算一次。
 *
 * @param {object[]} records - 整份库。
 * @returns {{ rows: object[], peers: Map<string, string[]> }}
 */
export function similarityGraph(records) {
  const rows = (Array.isArray(records) ? records : []).filter(comparable);
  const profiles = new Map(rows.map((row) => [row.id, profile(row)]));
  const peers = new Map(rows.map((row) => [row.id, []]));
  for (let i = 0; i < rows.length; i += 1) {
    for (let j = i + 1; j < rows.length; j += 1) {
      if (rows[i].id === rows[j].id) continue;
      if (!sameScope(rows[i], rows[j])) continue;
      if (!similarByProfile(profiles.get(rows[i].id), profiles.get(rows[j].id))) continue;
      peers.get(rows[i].id).push(rows[j].id);
      peers.get(rows[j].id).push(rows[i].id);
    }
  }
  return { rows, peers };
}

/**
 * 每条记忆的相似条数（id -> 数量）。面板用它给行挂提示。
 *
 * @param {object[]} records - 整份库。
 * @param {{ rows: object[], peers: Map<string, string[]> }} [graph] - 已建好的邻接表；
 *   传了就直接吃它，不再重算两两比较。
 * @returns {Map<string, number>}
 */
export function similarCounts(records, graph = null) {
  const source = graph?.peers ?? similarityGraph(records).peers;
  const counts = new Map();
  for (const [id, peers] of source) {
    if (peers.length) counts.set(id, peers.length);
  }
  return counts;
}

/// 整理时默认保留哪条：固定项 > 已验证 > 被读过 > 被注入过 > 更新时间。
/// 只用于**建议**，用户可以在弹窗里改；不是自动裁决。
function keeperRank(left, right) {
  if (Boolean(left.pinned) !== Boolean(right.pinned)) return left.pinned ? -1 : 1;
  const leftVerified = left.verification === 'verified';
  const rightVerified = right.verification === 'verified';
  if (leftVerified !== rightVerified) return leftVerified ? -1 : 1;
  const use = (Number(right.use_count) || 0) - (Number(left.use_count) || 0);
  if (use) return use;
  const recall = (Number(right.recall_count) || 0) - (Number(left.recall_count) || 0);
  if (recall) return recall;
  const updated = String(right.updated_at || '').localeCompare(String(left.updated_at || ''));
  if (updated) return updated;
  return String(left.id || '').localeCompare(String(right.id || ''));
}

/**
 * 把整份库分成互不重叠的「疑似重复组」。
 *
 * **贪心星形，不做传递闭包**：A 像 B、B 像 C 不代表 A 像 C；用连通分量会把一条
 * 弱链拖成一整个大组，用户一次要停用十几条互不相像的记忆。这里以**邻居最多**的那条
 * 为种子（先收全星形），只收与种子相似的成员；保留项再按固定/已验证/使用次数在成员里
 * 另算。已经进过组的成员不再参与，保证一个 id 只出现一次。
 *
 * @param {object[]} records - 整份库（可含停用、交接；由 `comparable` 过滤）。
 * @param {{ rows: object[], peers: Map<string, string[]> }} [graph] - 已建好的邻接表；
 *   传了就直接吃它，不再重算两两比较。
 * @returns {{ suggestedId: string, members: object[] }[]}
 */
export function tidyClusters(records, graph = null) {
  const rows = (Array.isArray(records) ? records : []).filter(comparable);
  // 邻接表只建一次：自己建，或吃面板已经建好的那份（行提示与整理分组共用）。
  // 传入的邻接表可能覆盖更大的范围，这里只保留本次这些行之间的邻居。
  const byId = new Map(rows.map((row) => [row.id, row]));
  const source = graph?.peers ?? similarityGraph(rows).peers;
  const peers = new Map(rows.map((row) => [row.id, []]));
  for (const row of rows) {
    for (const id of source.get(row.id) || []) {
      if (byId.has(id)) peers.get(row.id).push(id);
    }
  }
  // **先找中心，再选保留项**：中心是最多邻居的那条，用它做种子才能把三条暗色主题
  // 这种「A 像 B、A 像 C、但 B 不像 C」的星形收全。若直接拿「最该保留」的 B 当种子，
  // C 会被拆成孤点；而保留项在成员里按固定/验证/使用次数另算。
  const ordered = rows
    .slice()
    .sort((left, right) =>
      (peers.get(right.id)?.length || 0) - (peers.get(left.id)?.length || 0) ||
      keeperRank(left, right)
    );
  const visited = new Set();
  const clusters = [];
  for (const seed of ordered) {
    if (visited.has(seed.id)) continue;
    visited.add(seed.id);
    const members = [seed];
    for (const id of peers.get(seed.id) || []) {
      if (visited.has(id)) continue;
      const row = byId.get(id);
      if (!row) continue;
      visited.add(id);
      members.push(row);
    }
    if (members.length < 2) continue;
    members.sort(keeperRank);
    clusters.push({ suggestedId: members[0].id, members });
  }
  // 大组先列：用户先处理最明显的噪声；同样大小时按建议保留项的时间排，顺序稳定。
  return clusters.sort((left, right) =>
    right.members.length - left.members.length ||
    String(right.members[0]?.updated_at || '').localeCompare(String(left.members[0]?.updated_at || '')) ||
    String(left.suggestedId).localeCompare(String(right.suggestedId))
  );
}

/**
 * 把弹窗里的选择折成后端命令的入参。
 *
 * `choices[i]` 是第 i 组的 `{ enabled, keepId }`；缺省视为处理该组、保留建议项。
 * 只做形状归一，不做语义判断——真正的不变式由 Rust 的 `memory::tidy` 再校验一遍。
 *
 * `limits` 是后端给的**真值**（`memory_status` 的 `max_tidy_groups` /
 * `max_tidy_duplicates`）：一次整理有上限，超出的组本轮不处理并记进 `deferred`，
 * 而不是发过去让后端整批拒收。前端不自己抄这两个数。
 *
 * @param {{ suggestedId: string, members: object[] }[]} clusters
 * @param {{ enabled?: boolean, keepId?: string }[]} [choices]
 * @param {{ groups?: number, duplicates?: number }} [limits]
 * @returns {{ groups: { keep_id: string, duplicate_ids: string[] }[], disabled: number, deferred: number[] }}
 */
export function tidyApplyPlan(clusters, choices = [], limits = null) {
  const groups = [];
  const deferred = [];
  let disabled = 0;
  const maxGroups = Number(limits?.groups) > 0 ? Number(limits.groups) : Infinity;
  const maxDuplicates = Number(limits?.duplicates) > 0 ? Number(limits.duplicates) : Infinity;
  (Array.isArray(clusters) ? clusters : []).forEach((cluster, index) => {
    const choice = choices[index] || {};
    if (choice.enabled === false) return;
    const members = Array.isArray(cluster?.members) ? cluster.members : [];
    if (members.length < 2) return;
    const keepId = members.some((row) => row.id === choice.keepId)
      ? choice.keepId
      : cluster.suggestedId;
    const duplicateIds = members.filter((row) => row.id !== keepId).map((row) => row.id);
    if (!keepId || duplicateIds.length === 0) return;
    if (groups.length >= maxGroups || disabled + duplicateIds.length > maxDuplicates) {
      deferred.push(index);
      return;
    }
    groups.push({ keep_id: keepId, duplicate_ids: duplicateIds });
    disabled += duplicateIds.length;
  });
  return { groups, disabled, deferred };
}
