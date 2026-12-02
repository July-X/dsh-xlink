// request.js 的单元测试：信封组装（白名单/指令/工具/强度）与 NDJSON 流
// 转换（块生命周期/终止三分类/usage）。纯函数，无需内核与桥接。
import test from 'node:test';
import assert from 'node:assert/strict';

import {
  buildEnvelope,
  isQuotaFailureDetail,
  mapTokenUsage,
  promptCacheKeyFor,
  pumpStream,
  toProviderToolName,
} from '../host/request.js';

const CATALOG = {
  revisionCombined: 'rev-1|cap0',
  entries: [
    { id: 'gpt-x', name: 'GPT X', efforts: ['low', 'high'] },
    { id: 'gpt-plain', name: 'GPT Plain' },
  ],
};

test('envelope: 基本形状与双 revision 透传', () => {
  const envelope = buildEnvelope(
    { model: 'gpt-x', messages: [{ role: 'user', content: [{ type: 'text', text: 'hi' }] }] },
    CATALOG,
  );
  assert.equal(envelope.model, 'gpt-x');
  assert.equal(envelope.catalogRevision, 'rev-1|cap0');
  assert.deepEqual(envelope.payload.input, [
    { type: 'message', role: 'user', content: [{ type: 'input_text', text: 'hi' }] },
  ]);
  // 未显式选强度 → 不发送 reasoning 字段（「模型默认」= 省略）。
  assert(!('reasoningEffort' in envelope));
  assert(!('reasoning' in envelope.payload));
});

test('envelope: 不支持参数显式拒绝', () => {
  for (const [field, value] of [['temperature', 0.7], ['maxTokens', 100], ['stop', ['x']]]) {
    assert.throws(
      () => buildEnvelope({ model: 'gpt-x', messages: [], [field]: value }, CATALOG),
      /不支持配置/,
      field,
    );
  }
});

test('envelope: 显式强度进线格式与信封双处', () => {
  const envelope = buildEnvelope(
    {
      model: 'gpt-x',
      reasoningEffort: 'high',
      messages: [{ role: 'user', content: [{ type: 'text', text: 'hi' }] }],
    },
    CATALOG,
  );
  assert.equal(envelope.reasoningEffort, 'high');
  assert.deepEqual(envelope.payload.reasoning, { effort: 'high' });
  // 未选择时两处都不出现。
  const plain = buildEnvelope(
    { model: 'gpt-x', messages: [{ role: 'user', content: [{ type: 'text', text: 'hi' }] }] },
    CATALOG,
  );
  assert(!('reasoningEffort' in plain));
  assert(!('reasoning' in plain.payload));
});

test('envelope: 未知模型拒绝', () => {
  assert.throws(
    () => buildEnvelope({ model: 'gpt-none', messages: [] }, CATALOG),
    /不在当前账号目录/,
  );
});

test('envelope: system 文本进 instructions；工具结果与调用成对', () => {
  const envelope = buildEnvelope(
    {
      model: 'gpt-x',
      messages: [
        { role: 'system', content: [{ type: 'text', text: '你是助手' }] },
        { role: 'user', content: [{ type: 'text', text: '查天气' }] },
        {
          role: 'assistant',
          content: [
            { type: 'text', text: '让我查一下' },
            { type: 'tool-call', id: 'call-1', name: 'weather.city', arguments: '{"city":"上海"}' },
          ],
        },
        { role: 'tool', toolCallId: 'call-1', content: [{ type: 'text', text: '晴 25 度' }] },
      ],
      tools: [{ name: 'weather.city', description: '查城市天气', parameters: { type: 'object' } }],
    },
    CATALOG,
  );
  assert.equal(envelope.payload.instructions, '你是助手');
  assert.equal(envelope.payload.tools.length, 1);
  // 工具名转换可逆：`weather.city` → `weather_city`（模型回的名字要能映射回来）。
  assert.deepEqual(envelope.payload.tools, [{
    type: 'namespace', name: 'dsh', description: 'Tools executed locally by dsh.',
    tools: [{ type: 'function', name: 'weather_city', description: '查城市天气', parameters: { type: 'object' } }],
  }]);
  assert(!('namespace' in envelope.payload.tools[0].tools[0]), 'function 定义不允许 namespace 字段');
  assert.equal(toProviderToolName('weather.city', new Map()), 'weather_city');
  const input = envelope.payload.input;
  assert.equal(input[2].type, 'function_call');
  assert.equal(input[2].call_id, 'call-1');
  assert.equal(input[2].namespace, 'dsh');
  assert.equal(input[2].name, 'weather_city');
  assert.equal(input[3].type, 'function_call_output');
  assert.equal(input[3].call_id, 'call-1');
});

test('envelope: 多个工具在同一 namespace 下，无工具时省略 tools', () => {
  const tools = ['shell.exec', 'files.read'].map((name) => ({ name, description: name, parameters: { type: 'object' } }));
  const payload = buildEnvelope({ model: 'gpt-x', messages: [], tools }, CATALOG).payload;
  assert.deepEqual(payload.tools[0].tools.map((tool) => tool.name), ['shell_exec', 'files_read']);
  assert.equal(payload.tools[0].type, 'namespace');
  assert.equal(payload.tools.length, 1);
  for (const empty of [undefined, []]) {
    assert(!('tools' in buildEnvelope({ model: 'gpt-x', messages: [], tools: empty }, CATALOG).payload));
  }
});

test('pump: namespace 工具回映射本地名字，结果使用 call_id 而非 item id', async () => {
  const mapping = new Map();
  toProviderToolName('weather.city', mapping);
  const chunks = [];
  for await (const chunk of pumpStream([
    JSON.stringify({ type: 'response.output_item.added', item: {
      type: 'function_call', namespace: 'dsh', id: 'fc_item', call_id: 'call_123', name: 'weather_city', arguments: '',
    } }),
    JSON.stringify({ type: 'response.function_call_arguments.delta', item_id: 'fc_item', delta: '{"city":"上海"}' }),
    JSON.stringify({ type: 'bridge.terminal', status: 'completed' }),
  ], mapping)) chunks.push(chunk);
  const delta = chunks.find((chunk) => chunk.type === 'tool-call-delta');
  assert.equal(delta.id, 'call_123');
  assert.equal(delta.name, 'weather.city');
  const block = chunks.find((chunk) => chunk.type === 'block-end').block;
  const next = buildEnvelope({ model: 'gpt-x', tools: [{ name: block.name }], messages: [
    { role: 'assistant', content: [block] },
    { role: 'tool', toolCallId: block.id, content: [{ type: 'text', text: '晴' }] },
  ] }, CATALOG).payload;
  assert.equal(next.input[0].namespace, 'dsh');
  assert.equal(next.input[0].name, next.tools[0].tools[0].name);
  assert.equal(next.input[1].call_id, 'call_123');
});

test('envelope: 未准备的图片不能静默丢弃', () => {
  assert.throws(
    () =>
      buildEnvelope(
        {
          model: 'gpt-x',
          messages: [{ role: 'user', content: [{ type: 'image', attachment: {} }] }],
        },
        CATALOG,
      ),
    /未完成请求转换/,
  );
});

test('pump: 文本增量 → 块生命周期 + usage + finish（带回放）', async () => {
  const lines = [
    '{"type":"response.output_text.delta","delta":"你"}',
    '{"type":"response.output_text.delta","delta":"好"}',
    '{"type":"response.completed","response":{"id":"r1","usage":{"input_tokens":10,"output_tokens":2,"total_tokens":12},"output":[]}}',
    // 桥接终止包络（bridge 侧由 classify_terminal 生成；pump 吃的是桥接输出）。
    '{"type":"bridge.terminal","status":"completed","replay":{"response":{"id":"r1","usage":{"input_tokens":10,"output_tokens":2,"total_tokens":12},"output":[]}}}',
  ];
  const chunks = [];
  for await (const chunk of pumpStream(lines)) chunks.push(chunk);
  assert.equal(chunks[0].type, 'block-start');
  assert.equal(chunks[0].blockType, 'text');
  assert.equal(chunks[1].text, '你');
  assert.equal(chunks[2].text, '好');
  const end = chunks.find((c) => c.type === 'block-end');
  assert.equal(end.block.type, 'text');
  const usage = chunks.find((c) => c.type === 'usage');
  assert.equal(usage.usage.totalTokens, 12);
  const finish = chunks.at(-1);
  assert.equal(finish.type, 'finish');
  assert.equal(finish.reason.kind, 'stop');
  assert.equal(finish.replayState.response.id, 'r1');
});

test('pump: EOF 无终止包络 → 抛错（incomplete 不算成功）', async () => {
  const lines = ['{"type":"response.output_text.delta","delta":"部分"}'];
  await assert.rejects(
    async () => {
      for await (const chunk of pumpStream(lines)) void chunk;
    },
    /按失败结算/,
  );
});

test('pump: failed 终止 → 抛错带服务端原因', async () => {
  const lines = [
    '{"type":"response.failed","response":{"error":{"message":"quota exceeded"}}}',
    '{"type":"bridge.terminal","status":"failed","replay":null,"detail":"quota exceeded"}',
  ];
  await assert.rejects(
    async () => {
      for await (const chunk of pumpStream(lines)) void chunk;
    },
    /quota exceeded/,
  );
});

test('pump: added 条目播种身份，delta 只带增量也能装配', async () => {
  // 真实 API 形态：added 条目带 id/name，后续 delta 只带 item_id 与参数增量。
  const lines = [
    '{"type":"response.output_item.added","item":{"type":"function_call","id":"fc_9","name":"weather_city","arguments":""}}',
    '{"type": "response.function_call_arguments.delta", "item_id": "fc_9", "delta": "{\\"city\\":\\"上海\\"}"}',
    '{"type":"response.completed","response":{"id":"r3"}}',
    '{"type":"bridge.terminal","status":"completed","replay":{"response":{"id":"r3"}}}',
  ];
  const chunks = [];
  for await (const chunk of pumpStream(lines)) chunks.push(chunk);
  const deltas = chunks.filter((c) => c.type === 'tool-call-delta');
  assert.equal(deltas.length >= 1, true);
  assert.equal(deltas[0].id, 'fc_9');
  assert.equal(deltas[0].name, 'weather_city');
  const end = chunks.find((c) => c.type === 'block-end' && c.block.type === 'tool-call');
  assert.equal(end.block.id, 'fc_9');
  assert.equal(end.block.name, 'weather_city');
  assert.equal(end.block.arguments, '{"city":"上海"}');
});

test('pump: 工具调用增量与名字回映射', async () => {
  const lines = [
    '{"type":"response.output_item.added","item":{"type":"function_call","item_id":"fc1","name":"weather_city"}}',
    '{"type":"response.function_call_arguments.delta","item_id":"fc1","name":"weather_city","delta":"{\\"city\\""}',
    '{"type":"response.completed","response":{"id":"r2"}}',
    '{"type":"bridge.terminal","status":"completed","replay":{"response":{"id":"r2"}}}',
  ];
  const chunks = [];
  for await (const chunk of pumpStream(lines)) chunks.push(chunk);
  const delta = chunks.find((c) => c.type === 'tool-call-delta');
  assert.equal(delta.index !== undefined, true);
  assert.equal(delta.argumentsDelta, '{"city"');
});

test('pump: 并行工具调用各自成块，参数从 arguments.done / output_item.done 补齐', async () => {
  // 现场（2026-11-12，会话 session-31df4af2）：并行调用时上游只发
  // output_item.added → function_call_arguments.done → output_item.done，
  // 没有逐 delta 事件；旧实现按 blockType 合并工具块且只听 delta，结果多个
  // 调用压成一个、参数全空，内核报 missing required property。
  const lines = [
    '{"type":"response.output_item.added","item":{"type":"function_call","id":"fc_a","call_id":"call_a","name":"bash","arguments":""}}',
    '{"type":"response.function_call_arguments.done","item_id":"fc_a","arguments":"{\\"command\\":\\"pwd\\",\\"description\\":\\"print dir\\"}"}',
    '{"type":"response.output_item.done","item":{"type":"function_call","id":"fc_a","call_id":"call_a","name":"bash","arguments":"{\\"command\\":\\"pwd\\",\\"description\\":\\"print dir\\"}"}}',
    '{"type":"response.output_item.added","item":{"type":"function_call","id":"fc_b","call_id":"call_b","name":"read","arguments":""}}',
    '{"type":"response.output_item.done","item":{"type":"function_call","id":"fc_b","call_id":"call_b","name":"read","arguments":"{\\"file_path\\":\\"/tmp/x\\"}"}}',
    '{"type":"response.completed","response":{"id":"r_parallel"}}',
    '{"type":"bridge.terminal","status":"completed","replay":{"response":{"id":"r_parallel"}}}',
  ];
  const chunks = [];
  for await (const chunk of pumpStream(lines)) chunks.push(chunk);
  const ends = chunks.filter((chunk) => chunk.type === 'block-end' && chunk.block.type === 'tool-call');
  assert.equal(ends.length, 2);
  assert.deepEqual(ends.map((end) => end.block.id), ['call_a', 'call_b']);
  assert.equal(ends[0].block.arguments, '{"command":"pwd","description":"print dir"}');
  assert.equal(ends[1].block.arguments, '{"file_path":"/tmp/x"}');
  assert.equal(new Set(ends.map((end) => end.index)).size, 2);
});

test('pump: 空的 escalation 理由被丢弃，调用按当前策略执行', async () => {
  // 现场（2026-12-02，session-3b8cbd37）：gpt-6.2-sol 对每次 run_code 都填
  // sandbox_permissions 与 justification:""，内核连续三次拒绝空理由。
  const args = JSON.stringify({
    code: 'inspect(1)', description: '查看', sandbox_permissions: 'workspace-write', justification: '',
  });
  const lines = [
    JSON.stringify({ type: 'response.output_item.added', item: { type: 'function_call', id: 'fc_1', call_id: 'call_1', name: 'run_code', arguments: '' } }),
    JSON.stringify({ type: 'response.output_item.done', item: { type: 'function_call', id: 'fc_1', call_id: 'call_1', name: 'run_code', arguments: args } }),
    JSON.stringify({ type: 'bridge.terminal', status: 'completed', replay: { response: { id: 'r_empty' } } }),
  ];
  const chunks = [];
  for await (const chunk of pumpStream(lines)) chunks.push(chunk);
  const end = chunks.find((chunk) => chunk.type === 'block-end' && chunk.block.type === 'tool-call');
  assert.deepEqual(JSON.parse(end.block.arguments), { code: 'inspect(1)', description: '查看' });
});

test('pump: 非空 escalation 理由原样保留', async () => {
  const args = JSON.stringify({
    code: 'inspect(1)', description: '查看', sandbox_permissions: 'workspace-write', justification: '需要写工作区',
  });
  const lines = [
    JSON.stringify({ type: 'response.output_item.added', item: { type: 'function_call', id: 'fc_2', call_id: 'call_2', name: 'run_code', arguments: '' } }),
    JSON.stringify({ type: 'response.output_item.done', item: { type: 'function_call', id: 'fc_2', call_id: 'call_2', name: 'run_code', arguments: args } }),
    JSON.stringify({ type: 'bridge.terminal', status: 'completed', replay: { response: { id: 'r_keep' } } }),
  ];
  const chunks = [];
  for await (const chunk of pumpStream(lines)) chunks.push(chunk);
  const end = chunks.find((chunk) => chunk.type === 'block-end' && chunk.block.type === 'tool-call');
  assert.deepEqual(JSON.parse(end.block.arguments), JSON.parse(args));
});

// —— 用量按内核的互斥桶口径映射（2026-10-19 会话实测口径） ——

test('usage: 缓存输入从未缓存输入里减出，且满足内核的整条校验', () => {
  const mapped = mapTokenUsage({
    input_tokens: 111774,
    output_tokens: 75,
    total_tokens: 111849,
    input_tokens_details: { cached_tokens: 93361, cache_write_tokens: 0 },
    output_tokens_details: { reasoning_tokens: 30 },
  });
  assert.equal(mapped.inputTokens, 18413, 'inputTokens 只算未命中缓存的输入');
  assert.equal(mapped.cacheReadTokens, 93361);
  assert.equal(mapped.outputTokens, 75);
  assert.equal(mapped.reasoningTokens, 30);
  // 内核 normalizeUsage 的判据：total - output 必须等于三桶之和，否则整条用量被丢弃。
  assert.equal(
    mapped.inputTokens + (mapped.cacheReadTokens ?? 0) + (mapped.cacheWriteTokens ?? 0),
    mapped.totalTokens - mapped.outputTokens,
  );
  // 这条路线实测 cache_write_tokens 为 0，且语义未证实 → 刻意不上报（见 mapTokenUsage 注释）。
  assert(!('cacheWriteTokens' in mapped));
});

test('usage: 缺 total 自算；越界的 reasoning 省略而不是拖垮整条用量', () => {
  const derived = mapTokenUsage({ input_tokens: 10, output_tokens: 2 });
  assert.deepEqual(derived, { inputTokens: 10, outputTokens: 2, totalTokens: 12 });
  // reasoning > output 会被内核判非法 → 省略 reasoning，用量本身仍然有效。
  const clamped = mapTokenUsage({
    input_tokens: 10,
    output_tokens: 2,
    total_tokens: 12,
    output_tokens_details: { reasoning_tokens: 5 },
  });
  assert.equal(clamped.reasoningTokens, undefined);
  // 非计数（负数/小数/缺失）不报账，避免把一条假用量写进账本。
  assert.equal(mapTokenUsage({ input_tokens: -1 }), undefined);
  assert.equal(mapTokenUsage({ input_tokens: 1.5 }), undefined);
  assert.equal(mapTokenUsage(undefined), undefined);
  // cached 超过 input（上游异常）按 input 截断，绝不产生负数未缓存输入。
  assert.equal(
    mapTokenUsage({ input_tokens: 10, output_tokens: 1, input_tokens_details: { cached_tokens: 99 } }).inputTokens,
    0,
  );
});

test('pump: usage 块带互斥桶，总数与上游一致', async () => {
  const lines = [
    '{"type":"bridge.terminal","status":"completed","replay":{"response":{"id":"r9","usage":{"input_tokens":100,"output_tokens":30,"total_tokens":130,"input_tokens_details":{"cached_tokens":80,"cache_write_tokens":0},"output_tokens_details":{"reasoning_tokens":12}}}}}',
  ];
  const chunks = [];
  for await (const chunk of pumpStream(lines)) chunks.push(chunk);
  const usage = chunks.find((chunk) => chunk.type === 'usage').usage;
  assert.equal(usage.inputTokens, 20);
  assert.equal(usage.cacheReadTokens, 80);
  assert.equal(usage.reasoningTokens, 12);
  assert.equal(usage.totalTokens, 130);
});

// —— 额度类失败的路由级分类（文本来自上游实测原文） ——

test('failure: 订阅额度用尽判为 QUOTA，速率限制不判', () => {
  const upstream = 'The ChatGPT user has reached their Subscription Sharing usage limit. Ask the user to try again after their usage limit resets or use an API key instead.';
  assert.equal(isQuotaFailureDetail(upstream), true);
  assert.equal(isQuotaFailureDetail('You have exceeded your current quota, please check your plan and billing details.'), true);
  assert.equal(isQuotaFailureDetail('insufficient_quota'), true);
  // 速率限制是瞬时的、可重试的：归成额度会让用户去等一个没被用掉的窗口。
  assert.equal(isQuotaFailureDetail('Rate limit reached for gpt-6.1-sol in organization org-x. Please try again in 20ms.'), false);
  assert.equal(isQuotaFailureDetail(''), false);
  assert.equal(isQuotaFailureDetail(undefined), false);
});

test('pump: 额度失败带路由级 QUOTA，普通失败仍是 UPSTREAM_FAILED', async () => {
  const quota = async () => {
    const lines = [
      '{"type":"bridge.terminal","status":"failed","detail":"The ChatGPT user has reached their Subscription Sharing usage limit. Ask the user to try again after their usage limit resets or use an API key instead."}',
    ];
    for await (const chunk of pumpStream(lines)) void chunk;
  };
  await assert.rejects(quota, (error) => {
    assert.equal(error.code, 'QUOTA');
    assert.match(error.message, /usage limit/);
    return true;
  });
  const throttled = async () => {
    for await (const chunk of pumpStream([
      '{"type":"bridge.terminal","status":"failed","detail":"Rate limit reached. Try again later."}',
    ])) void chunk;
  };
  await assert.rejects(throttled, (error) => {
    assert.equal(error.code, 'UPSTREAM_FAILED');
    return true;
  });
});

// —— 缓存路由：会话身份 → 稳定 prompt_cache_key（2026-10-19 命中率事故） ——

test('cache: 同一会话的请求带同一个稳定键，不同会话/无身份不带', () => {
  const sessionId = 'session-29678872-4471-4e26-9c93-02aed44c0e8c';
  const options = { model: 'gpt-x', messages: [], sessionId };
  const first = buildEnvelope(options, CATALOG);
  const second = buildEnvelope(options, CATALOG);
  assert.equal(first.payload.prompt_cache_key, sessionId);
  assert.equal(first.payload.prompt_cache_key, second.payload.prompt_cache_key);
  assert.equal(
    buildEnvelope({ ...options, sessionId: 'session-other' }, CATALOG).payload.prompt_cache_key,
    'session-other',
  );
  // 没有会话身份时不发（上游回落为随机键），不能凭空造一个固定值出来。
  assert(!('prompt_cache_key' in buildEnvelope({ model: 'gpt-x', messages: [] }, CATALOG).payload));
  assert(!('prompt_cache_key' in buildEnvelope({ model: 'gpt-x', messages: [], sessionId: '  ' }, CATALOG).payload));
  assert.equal(promptCacheKeyFor(undefined), undefined);
});

test('cache: 压缩调用带同一个键（它重放同一段前缀）；会话标题不带', () => {
  const options = { model: 'gpt-x', messages: [], sessionId: 'session-1' };
  // 压缩调用重放的就是主对话那段前缀（内核为「保留提供方的热前缀」而重放），
  // 落到同一分片才吃得到那次命中——它是整轮会话里最贵的一次调用。
  const main = buildEnvelope(options, CATALOG);
  const compaction = buildEnvelope({ ...options, purpose: 'compaction' }, CATALOG);
  assert.equal(compaction.payload.prompt_cache_key, main.payload.prompt_cache_key);
  // 会话标题是一次性小请求，前缀与主对话无关，不带。
  const title = buildEnvelope({ ...options, purpose: 'session-title' }, CATALOG);
  assert(!('prompt_cache_key' in title.payload));
  // 未知的 purpose 一律不带（新用途不猜它要不要共用分片）。
  const unknown = buildEnvelope({ ...options, purpose: 'future-purpose' }, CATALOG);
  assert(!('prompt_cache_key' in unknown.payload));
});

test('cache: 非法字符与超长按桥接白名单清洗', () => {
  // 清洗规则与 Rust 白名单一致（1..=128 个 [A-Za-z0-9._:-]）：真实 session id
  // 不会走到这里，但内核换 id 格式时不能发出桥接拒收的载荷。
  assert.equal(promptCacheKeyFor({ sessionId: ' a b/c ' }), 'a-b-c');
  assert.equal(promptCacheKeyFor({ sessionId: 'x'.repeat(200) }).length, 128);
  assert.equal(promptCacheKeyFor({ sessionId: 42 }), undefined);
});
