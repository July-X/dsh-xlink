// 把回环桥的机器码映射到 DSH 的失败码。分类只在这里维护一份：适配器用它
// 决定提示与内核的重试入口，测试也直接读它，避免中文文案与错误码漂移。
//
// 登录不映射到 AUTH：DSH 会把 AUTH 的提示改写成「API 密钥无效」，还会隐藏
// 原文，和官方 agy 的重新登录流程不符。连接、限流、额度、内容拒绝则用内核
// 已有的稳定码，让工作台分别提供「继续生成」或明确的停止原因。
const llmCodes = Object.freeze({
  connection_lost: "TRANSPORT",
  shared_frontend_lost: "SERVER",
  connection_timeout: "TIMEOUT",
  rate_limit: "RATE_LIMIT",
  quota: "QUOTA",
  content_refused: "CONTENT_REFUSED",
  no_text: "EMPTY_RESPONSE",
  // 未知失败允许用户手动继续生成；providerRetryPolicy 仍是 maxRetries 0，
  // 不会替用户自动重放。
  error: "SERVER",
  needs_login: "INVALID_REQUEST",
});

export function llmFailureCode(code) {
  return llmCodes[code] ?? "INVALID_REQUEST";
}

export function isConnectionFailure(value) {
  return value?.bridgeCode === "connection_lost"
    || value?.bridgeCode === "connection_timeout"
    || value?.code === "TRANSPORT"
    || value?.code === "TIMEOUT";
}

export function isAbortFailure(value, signal) {
  return signal?.aborted === true || value?.name === "AbortError";
}
