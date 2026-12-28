// Required quality gate: release always tests every lane; Desktop CI accepts
// skipped platform jobs only if the successful scope job explicitly excluded them.
import { pathToFileURL } from 'node:url';

const RELEASE_JOBS = ['quality-js', 'quality-rust'];

export function checkQualityResults(results, mode = 'release') {
  if (mode === 'release') {
    return RELEASE_JOBS.filter((job) => results?.[job]?.result !== 'success');
  }
  if (mode !== 'ci') return ['invalid-quality-mode'];

  const scope = results?.scope;
  const outputs = scope?.outputs;
  if (scope?.result !== 'success' ||
      !['js', 'rust', 'windows', 'native_ui'].every((key) => ['true', 'false'].includes(outputs?.[key])) ||
      !(outputs?.base === ':full' || /^[a-f0-9]{40}$/i.test(outputs?.base ?? ''))) {
    return ['scope'];
  }

  const enabled = {
    'quality-js': outputs.js === 'true',
    'quality-rust': outputs.rust === 'true' || outputs.native_ui === 'true',
    'windows-compile': outputs.windows === 'true' || outputs.native_ui === 'true',
  };
  return Object.entries(enabled)
    .filter(([job, needed]) => results?.[job]?.result !== (needed ? 'success' : 'skipped'))
    .map(([job]) => job);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const failed = checkQualityResults(JSON.parse(process.env.QUALITY_RESULTS ?? 'null'), process.env.QUALITY_MODE ?? 'release');
    if (failed.length > 0) {
      throw new Error(`Quality jobs did not match required results: ${failed.join(', ')}`);
    }
    console.log('All required quality checks passed.');
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
