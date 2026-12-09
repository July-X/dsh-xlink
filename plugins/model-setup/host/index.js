// 内部客户端模块的加载锚点：无账号、无模型、无用户开关。
// host 半边不 import 任何内核包（判据全在 client 半边），因此 peers 为空。
export const name = 'xlink-model-setup';
export function apply() {}
