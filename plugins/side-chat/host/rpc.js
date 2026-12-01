/**
 * exact fetch route 的内核信封适配层（`client-request` / `server-response`）。
 *
 * @module xlink-side-chat/rpc
 */
const ENDPOINT_PATTERN = /^[A-Za-z0-9_$.-]+$/;

/**
 * 构造 `/api/xlink-side-chat` 的 fetch 处理器。
 *
 * @param {{ dispatch: (method: string, payload: object, signal?: AbortSignal) => Promise<object>, logger?: object }} options
 * @returns {(request: Request) => Promise<Response>}
 */
export function createFetchRouteHandler({ dispatch, logger } = {}) {
  const envelope = (rpcId, result) =>
    Response.json({ type: 'server-response', rpcId, result });

  const badRequest = (issues) =>
    new Response(
      JSON.stringify({
        type: 'server-response',
        rpcId: 'invalid-request',
        result: {
          ok: false,
          error: {
            code: 'gateway/bad-request',
            message: 'invalid client-request message',
            details: { issues },
          },
        },
      }),
      { status: 400, headers: { 'content-type': 'application/json' } },
    );

  return async function handleFetchRoute(request) {
    let message = null;
    try {
      message = await request.json();
    } catch {
      return badRequest(['body 不是合法 JSON']);
    }
    const issues = [];
    if (message === null || typeof message !== 'object' || Array.isArray(message)) {
      issues.push('body 不是对象');
      return badRequest(issues);
    }
    if (message.type !== 'client-request') {
      issues.push(`type 不是 client-request（实为 ${String(message.type ?? '')}）`);
    }
    const rpcId = typeof message.rpcId === 'string' ? message.rpcId : '';
    if (rpcId === '') {
      issues.push('rpcId 缺失或不是字符串');
    }
    const method = typeof message.method === 'string' ? message.method : '';
    if (!ENDPOINT_PATTERN.test(method)) {
      issues.push(`method 形状不合法（实为 ${String(message.method ?? '')}）`);
    }
    if (issues.length > 0) {
      return badRequest(issues);
    }

    let result;
    try {
      result = await dispatch(method, message.payload ?? {}, request.signal);
    } catch (error) {
      logger?.warn?.(
        `xlink-side-chat: exact route 派发 ${method} 失败：${String(error?.message ?? error)}`,
      );
      result = {
        ok: false,
        error: {
          code: 'gateway/internal',
          message: error instanceof Error ? error.message : String(error),
          details: {},
        },
      };
    }
    return envelope(rpcId, result);
  };
}
