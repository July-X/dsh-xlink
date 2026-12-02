/** 只取本轮唯一的真实用户文本；记忆等运行时上下文不进 CLI。 */
export function userText(messages) {
  const user = messages.filter((message) => message.source?.kind === "user"
    && message.source.rpcId && !message.source.principal);
  if (user.length !== 1) return;
  const message = user[0];
  if (message.content.some((block) => block.type !== "text")) return;
  const text = message.content.map((block) => block.text).join("").trim();
  return text ? { id: message.id, text } : undefined;
}
