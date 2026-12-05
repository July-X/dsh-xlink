/**
 * Read the current DSH Agent preset's persona for the Gemini adapter.
 *
 * The owner decision is to follow DSH's current preset instead of keeping a
 * second role text in the Gemini preference file. This helper deliberately
 * reads the live registry on every call: switching the DSH default preset
 * must affect the next Gemini turn without a restart and without a cache of
 * the previous prefix.
 */

const personaPlugin = "@deepseek-ai/dsh-persona";

function findPersonaRow(plugins) {
  let found;
  if (!Array.isArray(plugins)) return found;
  for (const row of plugins) {
    if (!row || typeof row !== "object") continue;
    if (row.id === "persona" || row.name === personaPlugin) {
      const prefix = row.config?.prefix;
      if (typeof prefix === "string" && prefix.trim()) found = prefix.trim();
    }
    const nested = findPersonaRow(row.config);
    if (nested) found = nested;
  }
  return found;
}

/** Replace the only prompt variable this adapter can resolve without the DSH prompt service. */
function fillModel(prefix, model) {
  return typeof model === "string" && model ? prefix.replaceAll("{{model}}", model) : prefix;
}

/**
 * @param {object | undefined} registry - `ctx.agentPresets`
 * @param {string | undefined} model - selected adapter model id
 * @param {object | undefined} logger - host logger; failures are logged, never thrown
 * @returns {{ presetId: string | null, presetName: string | null, persona: string }}
 */
export function currentPersona(registry, model, logger) {
  try {
    const presetId = typeof registry?.defaultId === "string" ? registry.defaultId.trim() : "";
    if (!presetId) return { presetId: null, presetName: null, persona: "" };
    const definition = registry.definitions?.get?.(presetId)?.config;
    const persona = findPersonaRow(definition?.plugins) ?? "";
    const name = typeof definition?.name === "string" && definition.name.trim()
      ? definition.name.trim() : presetId;
    return {
      presetId,
      presetName: name,
      persona: persona ? fillModel(persona, model) : "",
    };
  } catch (error) {
    logger?.warn?.(`Antigravity 无法读取 DSH 当前预设人设，本轮不发送角色：${error?.message ?? error}`);
    return { presetId: null, presetName: null, persona: "" };
  }
}
