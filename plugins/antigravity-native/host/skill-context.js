const maxSkillBytes = 8 * 1024;
// Match the Workbench's /name gesture without interpreting paths such as /usr/bin.
const skillGesture = /(?:^|\s)\/([a-z0-9]+(?:-[a-z0-9]+)*)(?=\s|$)/gu;

export async function explicitSkillContext(skills, agent, text, leadingSlash, signal, logger) {
  if (typeof skills?.get !== "function") return "";
  const names = new Set(Array.from(text.matchAll(skillGesture), (match) => match[1]));
  if (names.size === 0 || (leadingSlash && !names.has(leadingSlash))) return "";
  const deadline = AbortSignal.timeout(300);
  const lookup = { cwd: agent.session.header.cwd || undefined, scope: agent,
    signal: signal ? AbortSignal.any([signal, deadline]) : deadline };
  let context = "";
  for (const name of names) {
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
          if (limit <= 0) break;
          const body = Buffer.alloc(limit);
          const written = body.write(skill.content);
          context += heading + body.toString("utf8", 0, written) + note;
          break;
        }
      } else if (name === leadingSlash) {
        return "";
      }
    } catch {
      signal?.throwIfAborted();
      logger?.warn?.(`Antigravity 无法加载技能 /${name}`);
      if (name === leadingSlash) return "";
      if (deadline.aborted) break;
    }
  }
  return context;
}
