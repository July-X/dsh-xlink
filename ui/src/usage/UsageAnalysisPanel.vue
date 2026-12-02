<script setup>
// 用量分析（2026-10-28 用户要求）：侧栏「工作台」组的新入口，把原先分散在
// 概览页与两扇独立窗口里的用量信息聚合到一页。
//
// 页面顺序按用户原话：**上方是套餐用量，下方的详细页是原「模型用量」窗口的
// 内容**。独立窗口的组件、Rust 命令与 capability 全部保留（入口隐藏 ≠ 能力
// 删除），这里只借用 UsageWindow 的 inline 模式，不再从界面打开那扇窗。
//
// 多内核（2026-11-07 用户要求）：这一页是**两个内核共用**的。上方套餐卡是壳
// 自己的云端额度（凭据由壳维护），与内核无关；下方模型用量卡读的是壳记的账，
// 也与内核无关。内核维度已从页面级降到控件级，这一页不再读内核状态。
// MiniMax 工作台自身的用量还没接入——那句话降成卡里的一行说明。
import { onMounted } from 'vue';
import PageHeadIcon from '../shell/PageHeadIcon.vue';
import { InfoFilled } from '@element-plus/icons-vue';
import { mcodeExperience } from '../kernel/experience.js';
import SubscriptionUsageCard from '../subscription/SubscriptionUsageCard.vue';
import UsageWindow from './UsageWindow.vue';
import { acpUsage, formatTokens, loadAcpUsage } from './usage.js';

onMounted(() => {
  loadAcpUsage();
});

// 这一页的数据与内核无关：套餐额度五张卡两个内核下完全一样，模型用量那份读数
// 也一直都在（它读的是壳自己记的账）。所以整页不再按内核状态分叉，也不读内核
// 选择。MiniMax 工作台自身的用量还没接入——那句话降成一行说明，只在体验开着时出现。
// 页头说明收进标题旁的 ⓘ（Kami 合同 §3.1）。
const PAGE_DESC = '云端套餐剩余额度与本机模型 token 消耗：上方看额度，下方看趋势。';
</script>

<template>
  <section class="panel usage-analysis-panel">
    <div class="page-head">
      <div class="page-head__text"><PageHeadIcon :page="'usage'" />
        <h1 class="page-title">用量分析</h1>
        <el-tooltip placement="bottom-start" effect="dark" :content="PAGE_DESC">
          <el-icon class="head-tip-icon" tabindex="0" role="note" :aria-label="PAGE_DESC"><InfoFilled /></el-icon>
        </el-tooltip>
      </div>
    </div>

    <!-- 上方：套餐用量（原概览页那张卡，2026-10-28 整体迁入）。 -->
    <SubscriptionUsageCard />

    <!-- Antigravity CLI 只上报上下文窗口 used/size，口径与模型 token 账目分开。 -->
    <div v-if="acpUsage.sessions.length" class="card acp-usage-card">
      <div class="acp-usage-head">
        <h2 class="acp-usage-title">Antigravity CLI 上下文</h2>
        <span class="acp-usage-note">ACP 会话的上下文窗口占用，不是账单 token</span>
      </div>
      <ul class="acp-usage-list">
        <li v-for="session in acpUsage.sessions" :key="session.id">
          <span class="acp-usage-name" :title="session.project">{{ session.title || session.project }}</span>
          <span class="acp-usage-value">{{ formatTokens(session.used) }} / {{ formatTokens(session.size) }}</span>
        </li>
      </ul>
    </div>

    <!-- 下方：模型用量详情（原独立窗口的详细页）。窗口壳退场后由这张卡
         提供表面与描边，内边距归零让窗口自己的 head / main / footer 贴边。
         这张卡不按内核分叉：内核那份读数一直都在，MiniMax 工作台自身的用量
         还没接入——那只是一行说明，不占掉一整块，也不另起一页。 -->
    <div class="card usage-model-card">
      <p v-if="mcodeExperience" class="memory-note usage-model-note">
        暂未统计 MiniMax 工作台用量
        <el-tooltip
          placement="top"
          effect="dark"
          content="下方「外部工具」里的 MiniMax Desktop 仅统计桌面端应用本身的数据，不包含此处的 MiniMax 工作台。"
        >
          <el-icon
            class="head-tip-icon"
            tabindex="0"
            :aria-label="'暂未统计 MiniMax 工作台用量：下方「外部工具」里的 MiniMax Desktop 仅统计桌面端应用本身的数据，不包含此处的 MiniMax 工作台。'"
          ><InfoFilled /></el-icon>
        </el-tooltip>
      </p>
      <UsageWindow inline />
    </div>
  </section>
</template>

<style scoped>
/* 卡只负责表面与描边：内嵌内容自带 head 的内边距与分隔线，这里再给 16px
   会得到「卡里再套一层卡头」的双层内边距。`overflow: hidden` 让圆角裁切
   内嵌内容自己的头部底边。 */
.acp-usage-card {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.acp-usage-head {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 8px;
}

.acp-usage-title {
  margin: 0;
  font-size: var(--fs-block-heading);
  font-family: var(--font-serif);
  font-weight: 600;
}

.acp-usage-note {
  color: var(--text-muted);
  font-size: var(--fs-3);
}

.acp-usage-list {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.acp-usage-list li {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  font-size: var(--fs-4);
}

.acp-usage-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.acp-usage-value {
  flex: none;
  color: var(--text-secondary);
  font-variant-numeric: tabular-nums;
}

.usage-model-card {
  padding: 0;
  gap: 0;
  overflow: hidden;
  min-width: 0;
}

/* 那行说明：小字沿用记忆页那一族（.memory-note 是全局类），这里只给位置与
   内边距——卡本身不留内边距（见上）。 */
.usage-model-note {
  padding: 12px 20px;
}
</style>
