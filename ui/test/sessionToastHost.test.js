// 会话页的 toast 不许再把内嵌工作台藏起来（2026-12-08 用户报）。
//
// 现象：点侧栏「检查应用更新」，工作台整块空约 3 秒，直到「已是最新」的提示消失。
// 根因不是更新检查本身：ElMessage 固定在视口顶部中央，与会话插槽（原生子 WebView）
// 相交，sessionSurfaces.js 把它当成遮挡插槽的浮层，hideSessionSlot() 把工作台藏到
// 提示结束。原生视图盖住页内一切浮层，所以提示也不能留在 body；它得挂进会话工具栏
// 这条面板自有 chrome 上，工作台才不用消失。
//
// 判据只钉接线（宿主入口 / 组件挂载 / 样式落位）。真实遮挡关系要实测截图，源码
// 扫描与纯函数都证明不了。
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';

const read = (path) => readFileSync(path, 'utf8');
// 扫注释会把自己写的解释当成接线（本文件第一版就栽在这：把调用注释掉，判据仍绿）。
const code = (path) => read(path).replace(/<!--[\s\S]*?-->/g, '').replace(/^\s*[/][/].*$/gm, '');
const NOTIFY = 'ui/src/shell/notify.js';
const PANEL = 'ui/src/shell/SessionSurfacePanel.vue';

test('toast 宿主有唯一出入口，默认仍挂在 body', () => {
  const notify = code(NOTIFY);
  assert.match(notify, /export function setToastHost\(element\)/, 'notify.js 必须暴露宿主设置入口');

  const options = notify.match(/const toastOptions = \(ms\) => \(\{([\s\S]*?)\}\);/);
  assert.ok(options, 'toastOptions 必须是共享选项的唯一出处');
  assert.match(options[1], /appendTo: toastHost \|\| undefined/, '宿主为空时必须退回 body，不能挂在 undefined 上');
  assert.match(options[1], /customClass: toastHost \? 'session-notice' : ''/, '宿主存在时要带样式钩子，否则工具栏里的提示还是固定定位');
});

test('会话页挂载时接管 toast，卸载时交还', () => {
  const panel = code(PANEL);
  assert.match(panel, /import \{ setToastHost \} from '\.\/notify\.js'/, '会话页必须从共享通知层取宿主接口');
  assert.match(panel, /<header ref="toolbar" class="session-toolbar">/, '工具栏是宿主：它整条位于原生插槽之上');
  assert.match(panel, /onMounted\(\(\) => \{[\s\S]*?setToastHost\(toolbar\.value\)/, '挂载时设宿主');
  assert.match(panel, /onBeforeUnmount\(\(\) => \{[\s\S]*?setToastHost\(null\)/, '卸载时清宿主，否则别的页面也往已拆掉的工具栏里塞提示');
});

test('工具栏里的 toast 不占插槽：静态定位、单行省略', () => {
  const panel = code(PANEL);
  assert.match(panel, /\.session-toolbar :deep\(\.el-message\.session-notice\)/, '需要专门的落位规则（运行期节点没有 data-v，只能 :deep）');
  assert.match(panel, /position: static;/, '默认 fixed 会落回视口顶部——正是与会话插槽相交、触发隐藏的那个位置');
  assert.match(panel, /\.el-message__content\)[\s\S]*?text-overflow: ellipsis/, '工具栏只有一行，长文案必须省略');
});
