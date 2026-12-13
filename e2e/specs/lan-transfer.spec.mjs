import { browser, expect } from "@wdio/globals";
import { readFileSync } from "node:fs";
import { validateRequest, validateResponse } from "../../ui/src/shell/ipc-schema.js";

const contract = JSON.parse(readFileSync(new URL("../../contracts/ipc-contract.json", import.meta.url), "utf8"));

async function call(request) {
  validateRequest(contract, "lan_transfer", { request });
  // WebView’s embedded driver can unwrap rejected promises before the async callback.
  await browser.execute((request) => {
    window.__lanTransferResult = null;
    window.__TAURI__.core.invoke("lan_transfer", { request }).then(
      (value) => { window.__lanTransferResult = { value }; },
      (error) => { window.__lanTransferResult = { reason: String(error) }; },
    );
  }, request);
  let result;
  await browser.waitUntil(async () => {
    result = await browser.execute(() => window.__lanTransferResult);
    return result !== null;
  });
  return result;
}

describe("XLinkSender（隔离 Windows 桌面）", () => {
  it("真实 WebView 验证响应契约、默认关闭接收，且无网卡时拒绝开启", async function () {
    if (process.platform !== "win32") return this.skip();
    await $("button.nav-item=局域网传输").click();
    // 等面板挂上，不等标题文字：这一页的 h1 放的是说明句（不是「局域网传输」），
    // 精确文本匹配既对不上、也会随说明改写而失效。
    await $(".lan-transfer").waitForDisplayed();
    await $(".lan-network").click();
    const receive = await $('[role="switch"][aria-label="允许接收"]');
    await expect(receive).toHaveAttribute("aria-checked", "false");
    await expect(receive).toBeDisabled();
    const { value } = await call({ action: "snapshot" });
    validateResponse(contract, "lan_transfer", value);
    expect(value.supported).toBe(true);
    expect(value.receiving).toBe(false);
    expect(value.selected).toBe(null);
    expect(Object.hasOwn(value, "pairing_code")).toBe(false);
    expect(value.peers).toEqual([]);
    const rejected = await call({ action: "set_receive", enabled: true });
    expect(rejected.reason).toContain("网卡");
    expect((await call({ action: "snapshot" })).value.receiving).toBe(false);
  });
});
