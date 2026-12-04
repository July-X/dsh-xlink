import { constants } from "node:fs";
import { lstat, open } from "node:fs/promises";
import { isAbsolute, join } from "node:path";

const ruleFiles = ["AGENTS.md", "CLAUDE.md", "GEMINI.md"];
const maxPrefixBytes = 32 * 1024;
const maxRuleFileBytes = 256 * 1024;
const decoder = new TextDecoder("utf-8", { fatal: true });

async function projectRules(cwd, cache, logger) {
  if (!cwd || !isAbsolute(cwd)) return "";
  for (const filename of ruleFiles) {
    const path = join(cwd, filename);
    try {
      const info = await lstat(path);
      const { size, mtimeMs } = info;
      if (!info.isFile()) throw new Error("不是普通文件");
      if (size > maxRuleFileBytes) throw new Error("超过 256 KiB");
      const cached = cache.get(path);
      if (cached?.size === size && cached.mtimeMs === mtimeMs) return cached.text;
      const file = await open(path, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0) | (constants.O_NONBLOCK ?? 0));
      try {
        const opened = await file.stat();
        if (!opened.isFile() || opened.dev !== info.dev || opened.ino !== info.ino
            || opened.size !== size || opened.mtimeMs !== mtimeMs) throw new Error("读取前文件已变更");
        const data = Buffer.alloc(size + 1);
        let offset = 0;
        while (offset < data.length) {
          const { bytesRead } = await file.read(data, offset, data.length - offset, offset);
          if (!bytesRead) break;
          offset += bytesRead;
        }
        if (offset !== size) throw new Error("读取时文件大小已变更");
        const text = decoder.decode(data.subarray(0, offset)).trim();
        if (text.includes("\0")) throw new Error("不是 UTF-8 文本");
        if (cache.size >= 32 && !cache.has(path)) cache.delete(cache.keys().next().value);
        cache.set(path, { size, mtimeMs, text });
        return text;
      } finally {
        await file.close();
      }
    } catch (error) {
      cache.delete(path);
      if (error.code !== "ENOENT") logger?.warn?.(`Antigravity 跳过项目规则 ${filename}：${error.code ?? error.message}`);
    }
  }
  logger?.debug?.("Antigravity 未找到可用的项目规则");
  return "";
}

export async function contextPrefix(cwd, role, budget, cache, logger, { skill, memory } = {}) {
  budget = Math.min(budget, maxPrefixBytes);
  const end = "\n[Gemini 上下文结束]\n\n";
  const start = (title) => `[Gemini 上下文 · ${title}]\n`;
  if (budget <= Buffer.byteLength(start("时间") + end)) return { text: "", memoryIncluded: false };

  let timer;
  const deadline = new Promise((resolve) => {
    timer = setTimeout(() => {
      logger?.warn?.("Antigravity 读取项目规则超时，本轮跳过");
      resolve("");
    }, 300);
    timer.unref();
  });
  const rules = await Promise.race([projectRules(cwd, cache, logger), deadline]).finally(() => clearTimeout(timer));
  const localTime = new Date().toLocaleString("sv-SE");
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const blocks = [];
  if (rules) blocks.push(["项目规则", rules]);
  if (typeof role === "string" && role.trim()) blocks.push(["角色", role.trim()]);
  if (skill) blocks.push(["技能", skill]);
  const memoryBlock = ["工作台记忆", memory];
  if (typeof memory === "string" && memory.trim()) blocks.push(memoryBlock);
  blocks.push(["时间", `${localTime} (${zone})`]);
  const render = (blocks) => blocks.map(([title, body]) => start(title) + body + end).join("");
  const full = render(blocks);
  const size = Buffer.byteLength(full);
  if (size <= budget) return { text: full, memoryIncluded: blocks.includes(memoryBlock) };

  const note = `[已截断，共 ${size} 字节]\n`;
  // The last block has the lowest priority. Reserve space for the truncation note.
  while (blocks.length && Buffer.byteLength(render(blocks) + note) > budget) {
    if (blocks.length === 1 && rules) {
      const room = budget - Buffer.byteLength(start("项目规则") + note + end);
      if (room <= 0) return { text: "", memoryIncluded: false };
      const data = Buffer.from(rules);
      let offset = Math.max(0, data.length - room);
      while ((data[offset] & 0xc0) === 0x80) offset++;
      blocks[0][1] = data.subarray(offset).toString("utf8");
      break;
    }
    blocks.pop();
  }
  if (blocks.length) blocks.at(-1)[1] = note + blocks.at(-1)[1];
  return { text: render(blocks), memoryIncluded: blocks.includes(memoryBlock) };
}
