const maxSkillBytes = 8 * 1024;
// Match the Workbench's /name gesture without interpreting paths such as /usr/bin.
const skillGesture = /(?:^|\s)\/([a-z0-9]+(?:-[a-z0-9]+)*)(?=\s|$)/gu;

export async function explicitSkillContext(skills, agent, text, leadingSlash, signal, logger) {
  const passthrough = { text: "", passThrough: Boolean(leadingSlash) };
  if (typeof skills?.get !== "function") return passthrough;
  const names = [...new Set(Array.from(text.matchAll(skillGesture), (match) => match[1]))];
  if (names.length === 0 || (leadingSlash && !names.includes(leadingSlash))) return passthrough;
  const deadline = AbortSignal.timeout(300);
  const lookup = { cwd: agent.session.header.cwd || undefined, scope: agent,
    signal: signal ? AbortSignal.any([signal, deadline]) : deadline };
  let context = "";
  for (const [index, name] of names.entries()) {
    try {
      lookup.signal.throwIfAborted();
      const skill = await skills.get(name, lookup);
      lookup.signal.throwIfAborted();
      if (skill?.invocation?.userInvocable === true && typeof skill.content === "string" && skill.content.trim()) {
        const heading = `${context ? "\n\n" : ""}/${name}\n`;
        const bytes = Buffer.byteLength(skill.content);
        const room = maxSkillBytes - Buffer.byteLength(context + heading);
        if (bytes <= room) {
          context += heading + skill.content;
        } else {
          const note = `\n[技能已截断，共 ${bytes} 字节]`;
          const limit = room - Buffer.byteLength(note);
          if (limit <= 0) {
            logger?.warn?.(`Antigravity 技能上下文达到 8 KiB 上限，跳过 /${name} 及剩余引用`);
            break;
          }
          const body = Buffer.alloc(limit);
          const written = body.write(skill.content);
          context += heading + body.toString("utf8", 0, written) + note;
          if (index < names.length - 1) logger?.warn?.("Antigravity 技能上下文达到 8 KiB 上限，跳过剩余引用");
          break;
        }
      } else if (name === leadingSlash) {
        return passthrough;
      }
    } catch {
      signal?.throwIfAborted();
      if (name === leadingSlash) {
        // A provider failure by itself does not establish that an unpublished ACP command is a skill.
        const listed = !deadline.aborted && typeof skills.list === "function"
          ? await skills.list(lookup).catch(() => []) : [];
        signal?.throwIfAborted();
        if (!listed.some((skill) => skill.name === name && skill.invocation?.userInvocable === true)) {
          logger?.warn?.(`Antigravity 无法确认或加载技能 /${name}，本轮按 ACP 原样转发`);
          return passthrough;
        }
      }
      logger?.warn?.(`Antigravity 无法加载技能 /${name}`);
      if (deadline.aborted) break;
    }
  }
  return { text: context, passThrough: false };
}
