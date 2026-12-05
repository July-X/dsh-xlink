import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, truncate, utimes, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { contextPrefix } from "../host/context-prefix.js";

async function fixture(t) {
  const cwd = await mkdtemp(join(tmpdir(), "gemini-context-"));
  t.after(() => rm(cwd, { recursive: true, force: true }));
  const cache = new Map();
  const warnings = [];
  const logger = { warn: (message) => warnings.push(message) };
  return {
    cwd, warnings,
    write: (file, text) => writeFile(join(cwd, file), text),
    prefix: async (budget = 65536, role, extra) => (await contextPrefix(cwd, role, budget, cache, logger, extra)).text,
  };
}

test("项目规则遵从优先级，分隔块含角色和当前时区", async (t) => {
  const { write, prefix } = await fixture(t);
  await write("GEMINI.md", "LAST");
  assert.match(await prefix(), /\nLAST\n/u);
  await write("CLAUDE.md", "FALLBACK");
  assert.match(await prefix(), /\nFALLBACK\n/u);
  await write("AGENTS.md", "\ufeff项目规则");
  const result = await prefix(65536, "TEST_ROLE");
  assert.ok(result.startsWith("[Gemini 上下文 · 项目规则]\n项目规则\n[Gemini 上下文结束]\n\n"));
  assert.ok(result.includes("[Gemini 上下文 · 角色]\nTEST_ROLE\n[Gemini 上下文结束]"));
  assert.match(result, /\[Gemini 上下文 · 时间\]\n\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2} /u);
  assert.ok(result.includes(`(${Intl.DateTimeFormat().resolvedOptions().timeZone})`));
  assert.ok(result.endsWith("[Gemini 上下文结束]\n\n"));
  assert.doesNotMatch(result, /FALLBACK|LAST/u);
});

test("统一预算逐块优先保留规则、角色、技能和记忆，只有规则可截断且保留尾部", async (t) => {
  const { cwd, write, prefix } = await fixture(t);
  const blocks = { skill: "/review\n" + "技能".repeat(17), memory: "记忆".repeat(18) };
  const role = "角色".repeat(12);
  await write("AGENTS.md", "规则".repeat(28));
  const full = await prefix(65536, role, blocks);
  const parts = full.match(/\[Gemini 上下文 · [\s\S]*?\n\[Gemini 上下文结束\]\n\n/gu);
  const size = Buffer.byteLength(full);
  const noteSize = Buffer.byteLength(`[已截断，共 ${size} 字节]\n`);
  const budgets = [size, ...[4, 3, 2, 1].map((count) => Buffer.byteLength(parts.slice(0, count).join("")) + noteSize)];
  const delivered = [];
  for (const budget of budgets) {
    const { text, memoryIncluded } = await contextPrefix(cwd, role, budget, new Map(), null, blocks);
    assert.ok(Buffer.byteLength(text) <= budget);
    delivered.push([...text.matchAll(/\[Gemini 上下文 · ([^\]]+)\]/gu)].map((match) => match[1]));
    assert.equal(memoryIncluded, text.includes("[Gemini 上下文 · 工作台记忆]"));
  }
  assert.deepEqual(delivered, [
    ["项目规则", "角色", "技能", "工作台记忆", "时间"],
    ["项目规则", "角色", "技能", "工作台记忆"],
    ["项目规则", "角色", "技能"],
    ["项目规则", "角色"],
    ["项目规则"],
  ]);
  for (const extra of [{ skill: "/review\n" + "大".repeat(1000) }, { memory: "旧".repeat(1000) }]) {
    assert.deepEqual(await contextPrefix(undefined, undefined, 250, new Map(), null, extra),
      { text: "", memoryIncluded: false });
  }
});

test("缺失、非法 UTF-8、非普通文件和过大文件让位给可用上下文", async (t) => {
  const { cwd, write, prefix, warnings } = await fixture(t);
  assert.doesNotMatch(await prefix(), /项目规则/u);
  assert.deepEqual(warnings, []);
  await write("AGENTS.md", Buffer.from([0xc3, 0x28]));
  await write("CLAUDE.md", "");
  await truncate(join(cwd, "CLAUDE.md"), 256 * 1024 + 1);
  await write("GEMINI.md", "SAFE_RULE");
  assert.match(await prefix(), /SAFE_RULE/u);
  assert.match(warnings[0], /AGENTS\.md/u);
  assert.match(warnings[1], /CLAUDE\.md.*超过 256 KiB/u);
  const path = join(cwd, "AGENTS.md");
  await rm(path);
  await mkdir(path);
  assert.match(await prefix(), /SAFE_RULE/u);
  assert.match(warnings[2], /AGENTS\.md.*不是普通文件/u);
});

test("预算先移除时间再移除角色，规则保留 UTF-8 尾部且标注原字节数", async (t) => {
  const { write, prefix } = await fixture(t);
  await write("AGENTS.md", "RULE");
  const role = "ROLE-" + "x".repeat(180);
  const full = await prefix(65536, role);
  const withoutTime = await prefix(Buffer.byteLength(full) - 1, role);
  assert.doesNotMatch(withoutTime, / · 时间/u);
  assert.match(withoutTime, /ROLE-/u);
  const withoutRole = await prefix(200, role);
  assert.doesNotMatch(withoutRole, / · (角色|时间)/u);
  assert.match(withoutRole, /RULE/u);
  await write("AGENTS.md", "HEAD-" + "汉🙂".repeat(8000) + "-TAIL");
  const truncated = await prefix();
  assert.ok(Buffer.byteLength(truncated) <= 32768);
  assert.ok(Buffer.byteLength(truncated) > 32760);
  assert.match(truncated, /已截断，共 \d+ 字节[\s\S]*-TAIL\n\[Gemini 上下文结束\]/u);
  assert.doesNotMatch(truncated, /HEAD-|\ufffd/u);
  assert.equal(await prefix(20), "");
});

test("规则缓存按文件路径、mtime 和大小失效", async (t) => {
  const { cwd, write, prefix } = await fixture(t);
  const path = join(cwd, "AGENTS.md");
  const first = new Date("2026-01-01T00:00:00Z");
  const next = new Date("2026-01-02T00:00:00Z");
  await write("AGENTS.md", "AAA");
  await utimes(path, first, first);
  assert.match(await prefix(), /\nAAA\n/u);
  await write("AGENTS.md", "BBB");
  await utimes(path, first, first);
  assert.match(await prefix(), /\nAAA\n/u);
  await utimes(path, next, next);
  assert.match(await prefix(), /\nBBB\n/u);
  await write("AGENTS.md", "CCCC");
  await utimes(path, next, next);
  assert.match(await prefix(), /\nCCCC\n/u);
  await rm(path);
  await write("CLAUDE.md", "DDDD");
  await utimes(join(cwd, "CLAUDE.md"), next, next);
  assert.match(await prefix(), /\nDDDD\n/u);
});
