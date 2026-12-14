// 造一个最小的前端产物目录：只跑 Rust 的门禁需要它在，但不需要真前端。
//
// tauri-codegen 在 `build.frontendDist` 指向的目录不存在时直接 panic
// （tauri-codegen/src/context.rs：`if !assets_path.exists() { panic!(...) }`），
// 所以任何编译本 crate 的命令（cargo test / clippy / check）都要求这个目录在。
//
// 真前端由 `npm run build:ui` 产出（tauri.conf.json 的 beforeBuildCommand），
// vite 的 emptyOutDir 会先清空整个目录——所以这个占位页**不可能**进安装包。
// 这里只在目录/页面不存在时补一个，绝不覆盖已经构建好的产物。
//
// 用法：node scripts/prepare-frontend-dist.mjs [目标目录]
// 默认目标目录是 ui/dist；给参数是为了让测试能在临时目录上跑。
import { existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const target = process.argv[2] ? resolve(process.argv[2]) : join(root, 'ui', 'dist');
const page = join(target, 'index.html');

if (existsSync(page)) {
  console.log(`前端产物已存在，不覆盖：${page}`);
} else {
  mkdirSync(target, { recursive: true });
  writeFileSync(page, '<!doctype html><html><body></body></html>\n');
  console.log(
    `最小前端产物已生成（${page}）：只用于让 Rust 门禁能编译，真前端由 npm run build:ui 产出。`,
  );
}
