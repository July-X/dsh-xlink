import { babelParse, parse } from 'vue/compiler-sfc';

export function bypassesTauriBridge(filename, source) {
  if (filename === 'ui/src/shell/bridge.js') return false;

  let blocks = [source];
  if (filename.endsWith('.vue')) {
    const { descriptor, errors } = parse(source, { filename });
    if (errors.length) throw new Error(`无法解析 ${filename}：${errors[0].message ?? errors[0]}`);
    blocks = [descriptor.script?.content, descriptor.scriptSetup?.content].filter(Boolean);
  }

  // shortcut: static API names in scripts only; extend if another Tauri entry point is introduced.
  function usesRawApi(node) {
    if (node === null || typeof node !== 'object') return false;
    if (node.type === 'Identifier' && /^__TAURI(?:_INTERNALS)?__$/.test(node.name)) return true;
    if (node.type === 'StringLiteral' && /^(__TAURI(?:_INTERNALS)?__|@tauri-apps\/api(?:\/.*)?)$/.test(node.value)) return true;
    return Object.values(node).some(usesRawApi);
  }

  return blocks.some((script) => usesRawApi(babelParse(script, { sourceType: 'module' })));
}
