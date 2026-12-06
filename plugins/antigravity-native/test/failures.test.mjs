import assert from "node:assert/strict";
import test from "node:test";
import { isAbortFailure, isConnectionFailure, llmFailureCode } from "../host/failures.js";

test("桥错误码映射到内核失败码，登录保留可操作文案而不是 AUTH", () => {
  assert.equal(llmFailureCode("connection_lost"), "TRANSPORT");
  assert.equal(llmFailureCode("connection_timeout"), "TIMEOUT");
  assert.equal(llmFailureCode("rate_limit"), "RATE_LIMIT");
  assert.equal(llmFailureCode("quota"), "QUOTA");
  assert.equal(llmFailureCode("content_refused"), "CONTENT_REFUSED");
  assert.equal(llmFailureCode("no_text"), "EMPTY_RESPONSE");
  assert.equal(llmFailureCode("error"), "SERVER");
  assert.equal(llmFailureCode("needs_login"), "INVALID_REQUEST");
  assert.equal(llmFailureCode("unrecognized"), "INVALID_REQUEST");
});

test("只有连接类失败允许自动重连，用户中止不重试", () => {
  assert.equal(isConnectionFailure({ bridgeCode: "connection_lost" }), true);
  assert.equal(isConnectionFailure({ bridgeCode: "connection_timeout" }), true);
  assert.equal(isConnectionFailure({ code: "TRANSPORT" }), true);
  assert.equal(isConnectionFailure({ code: "TIMEOUT" }), true);
  assert.equal(isConnectionFailure({ code: "RATE_LIMIT" }), false);
  assert.equal(isConnectionFailure({ bridgeCode: "quota" }), false);
  assert.equal(isConnectionFailure({ bridgeCode: "needs_login" }), false);
  assert.equal(isAbortFailure(Object.assign(new Error("aborted"), { name: "AbortError" }), undefined), true);
  assert.equal(isAbortFailure(new Error("reset"), { aborted: true }), true);
  assert.equal(isAbortFailure(new Error("reset"), { aborted: false }), false);
});
