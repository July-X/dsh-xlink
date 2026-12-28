// Design-only probe: no shell configuration, kernel installation, credentials or model calls.
// Pass paths to locally installed, pinned upstream packages (see the design document).
import assert from 'node:assert/strict'
import { createHash, randomUUID } from 'node:crypto'
import { mkdtemp, mkdir, readFile, writeFile, rename, lstat, stat, symlink, link, unlink, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, dirname, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const BEGIN = '<!-- dsh-xlink:global-agents:v1 '
const END = '<!-- dsh-xlink:global-agents:end -->\n'
const marker = /<!-- dsh-xlink:global-agents:/
const maxGlobal = 16 * 1024
const maxEffective = 32 * 1024
const hash = (text) => createHash('sha256').update(text, 'utf8').digest('hex')
const payload = (text) => text.endsWith('\n') ? text : `${text}\n`

// Pure prototype of the proposed native-file projection. `receipt` is the last committed
// managed digest, not authority for the local file. Production will persist it under runtime/.
function project(current, global, receipt = null) {
  if (global === null) return { content: current, receipt, changed: false }
  if (marker.test(global) || Buffer.byteLength(global) > maxGlobal) throw new Error('invalid global')
  const bom = current.startsWith('\ufeff') ? '\ufeff' : ''
  let local = current.slice(bom.length)
  if (local.startsWith(BEGIN)) {
    const lineEnd = local.indexOf('\n')
    const end = local.indexOf(END, lineEnd + 1)
    const header = local.slice(0, lineEnd)
    const match = /^<!-- dsh-xlink:global-agents:v1 sha256=([a-f0-9]{64}) -->$/.exec(header)
    if (lineEnd < 0 || end < 0 || !match || hash(local.slice(lineEnd + 1, end)) !== match[1]) throw new Error('managed block conflict')
    local = local.slice(end + END.length)
  } else if (receipt !== null) {
    throw new Error('managed block removed')
  }
  if (marker.test(local)) throw new Error('duplicate or malformed marker')
  const active = global.trim() !== ''
  const body = active ? payload(global) : ''
  const digest = active ? hash(body) : null
  const block = active ? `${BEGIN}sha256=${digest} -->\n${body}${END}` : ''
  const content = bom + block + local
  if (Buffer.byteLength(content) > maxEffective) throw new Error('effective instructions too long')
  return { content, receipt: digest, changed: content !== current }
}

async function syncFixture(file, global, receipt = null) {
  let previous = ''
  try {
    const info = await lstat(file)
    if (!info.isFile() || info.isSymbolicLink()) throw new Error('not a regular file')
    const bytes = await readFile(file)
    previous = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true }).decode(bytes)
  } catch (err) {
    if (err.code !== 'ENOENT') throw err
  }
  const next = project(previous, global, receipt)
  if (!next.changed) return next
  const temp = `${file}.${randomUUID()}.tmp`
  try {
    await writeFile(temp, next.content, { flag: 'wx', mode: 0o600 })
    await rename(temp, file)
  } finally {
    await rm(temp, { force: true })
  }
  return next
}

function acpSetup(params, capabilities, global) {
  if (!capabilities?.sessionCapabilities || !Object.hasOwn(capabilities.sessionCapabilities, 'systemPrompt') || capabilities.sessionCapabilities.systemPrompt === null || typeof capabilities.sessionCapabilities.systemPrompt !== 'object' || Array.isArray(capabilities.sessionCapabilities.systemPrompt) || !global?.trim()) return params
  return { ...params, systemPrompt: { mode: 'append', content: [{ type: 'text', text: global }] } }
}

const [dshPath, ...mcodePaths] = process.argv.slice(2)
if (!dshPath || mcodePaths.length === 0) {
  console.error('usage: node global-agents-feasibility.mjs PATH_TO_DSH_LOADER PATH_TO_MCODE_RUNTIME [MORE_MCODE_RUNTIMES]')
  process.exit(2)
}
// Scope upstream home before import; this is deliberately NOT the user home.
const root = await mkdtemp(join(tmpdir(), 'xlink-global-agents-probe-'))
const old = { HOME: process.env.HOME, USERPROFILE: process.env.USERPROFILE, DSH_HOME: process.env.DSH_HOME, AGENTS_HOME: process.env.AGENTS_HOME, MINIMAX_DATA_DIR: process.env.MINIMAX_DATA_DIR }
const counts = { passed: 0 }
function pass(name) { counts.passed++; console.log(`PASS ${name}`) }
try {
  const sharedDir = join(root, 'instructions')
  const shared = join(sharedDir, 'AGENTS.md')
  const dshHome = join(root, 'dsh', 'home')
  const dshFile = join(dshHome, 'AGENTS.md')
  const workspace = join(root, 'workspace')
  const separateAgentsHome = join(root, 'shared-agents-empty')
  await Promise.all([dshHome, workspace, sharedDir, separateAgentsHome].map(dir => mkdir(dir, { recursive: true })))
  process.env.HOME = root
  process.env.USERPROFILE = root
  process.env.DSH_HOME = dshHome
  process.env.AGENTS_HOME = separateAgentsHome
  process.env.MINIMAX_DATA_DIR = join(root, 'not-used')
  const dsh = await import(pathToFileURL(resolve(dshPath)).href)
  const dshOptions = { cwd: workspace, dshHome, agentsHome: separateAgentsHome, maxBytes: 32768, maxSourceBytes: 32768 }
  const dshRead = async () => (await dsh.loadBaselineInstructions(dshOptions))?.text ?? ''
  const alpha = '# 共同规则\nCLOUD-ALPHA-TEST\n'
  const beta = '# 共同规则\nCLOUD-BETA-TEST\n'
  const localDsh = '\ufeff# DSH 本地\r\nDSH-ONLY\r\n'
  const localMini = '# MiniMax 本地\r\nMINIMAX-ONLY\r\n'
  assert.deepEqual(project('LOCAL', null), { content: 'LOCAL', receipt: null, changed: false })
  pass('unconfigured authority leaves legacy file alone')
  await writeFile(shared, alpha)
  await writeFile(dshFile, localDsh)
  await writeFile(join(workspace, 'AGENTS.md'), 'PROJECT-ONLY\n')
  let d = await syncFixture(dshFile, await readFile(shared, 'utf8'))
  assert.equal(d.content.slice(-localDsh.slice(1).length), localDsh.slice(1))
  assert.ok(d.content.startsWith('\ufeff'))
  let rendered = await dshRead()
  assert.ok(rendered.includes('CLOUD-ALPHA-TEST') && rendered.includes('DSH-ONLY') && rendered.includes('PROJECT-ONLY'))
  assert.equal(rendered.match(/CLOUD-ALPHA-TEST/g)?.length, 1)
  pass('actual DSH instruction loader sees shared, local and project rule once')
  const before = await stat(dshFile)
  assert.equal((await syncFixture(dshFile, alpha, d.receipt)).changed, false)
  assert.equal((await stat(dshFile)).mtimeMs, before.mtimeMs)
  assert.equal(project(d.content, alpha, '0'.repeat(64)).receipt, d.receipt) // interrupted receipt update
  pass('unchanged projection performs no file replacement')
  for (const [i, mcodePath] of mcodePaths.entries()) {
    const miniHome = join(root, `mini-${i}`, 'home'); await mkdir(miniHome, { recursive: true })
    const miniFile = join(miniHome, 'AGENTS.md')
    const m = await import(pathToFileURL(resolve(mcodePath)).href)
    const port = m.createHarnessPortFromHost({ dataDir: miniHome })
    await writeFile(shared, alpha)
    if (i > 0) { d = await syncFixture(dshFile, alpha, d.receipt) }
    await writeFile(miniFile, localMini)
    let n = await syncFixture(miniFile, await readFile(shared, 'utf8'))
    assert.equal((await port.getGlobalInstructions()).content, n.content)
    assert.equal((await port.getGlobalInstructions()).maxBytes, maxEffective)
    assert.match(n.content, /CLOUD-ALPHA-TEST/)
    assert.ok(n.content.endsWith(localMini))
    pass(`actual MiniMax settings getter ${i + 1} reads projected file and local rules`)
    await writeFile(shared, beta)
    n = await syncFixture(miniFile, await readFile(shared, 'utf8'), n.receipt)
    assert.ok((await port.getGlobalInstructions()).content.includes('CLOUD-BETA-TEST'))
    assert.ok((await dshRead()).includes('CLOUD-ALPHA-TEST'))
    d = await syncFixture(dshFile, await readFile(shared, 'utf8'), d.receipt)
    rendered = await dshRead()
    assert.ok(rendered.includes('CLOUD-BETA-TEST') && rendered.includes('DSH-ONLY') && !rendered.includes('CLOUD-ALPHA-TEST'))
    assert.ok(!(await port.getGlobalInstructions()).content.includes('DSH-ONLY'))
    pass(`DSH → MiniMax ${i + 1} → DSH switch simulation refreshes only selected home`)
    // Actual native editor can destroy links: use task-owned targets only.
    await unlink(miniFile); await symlink(shared, miniFile)
    assert.equal((await port.getGlobalInstructions()).content, beta)
    await port.setGlobalInstructions({ content: 'NATIVE-EDIT\n' })
    assert.equal((await lstat(miniFile)).isSymbolicLink(), false)
    assert.equal(await readFile(shared, 'utf8'), beta)
    await unlink(miniFile); await link(shared, miniFile)
    await port.setGlobalInstructions({ content: 'NATIVE-HARDLINK-EDIT\n' })
    assert.notEqual((await stat(miniFile)).ino, (await stat(shared)).ino)
    assert.equal(await readFile(shared, 'utf8'), beta)
    pass(`actual MiniMax editor ${i + 1} replaces both symlink and hardlink (falsifies link design)`)
    await assert.rejects(syncFixture(miniFile, beta, n.receipt), /managed block removed/)
    assert.equal(await readFile(miniFile, 'utf8'), 'NATIVE-HARDLINK-EDIT\n')
    pass(`native editor removal ${i + 1} triggers conflict without data loss`)
  }
  const bad = d.content.replace('CLOUD-BETA-TEST', 'MANUAL-CONFLICT')
  assert.throws(() => project(bad, alpha, d.receipt), /managed block conflict/)
  assert.throws(() => project(d.content + END, alpha, d.receipt), /marker/)
  pass('changed or duplicate managed block rejected')
  assert.throws(() => project('', '中'.repeat(6000)), /invalid global/)
  assert.throws(() => project('x'.repeat(maxEffective), alpha), /too long/)
  pass('UTF-8 and effective file byte budgets reject overflow')
  d = await syncFixture(dshFile, '', d.receipt)
  assert.equal(await readFile(dshFile, 'utf8'), localDsh)
  assert.ok(!(await dshRead()).includes('CLOUD-BETA-TEST'))
  pass('explicit clear removes managed bytes only; preserves BOM and CRLF local file')
  const untouched = join(root, 'untouched.md'); await writeFile(untouched, 'DO-NOT-CHANGE')
  const symlinkFile = join(root, 'unsafe.md'); await symlink(untouched, symlinkFile)
  await assert.rejects(syncFixture(symlinkFile, alpha), /not a regular file/)
  assert.equal(await readFile(untouched, 'utf8'), 'DO-NOT-CHANGE')
  pass('projection refuses symlink target')
  const params = { cwd: workspace, mcpServers: [] }
  assert.deepEqual(acpSetup(params, {}, alpha), params)
  assert.deepEqual(acpSetup(params, { sessionCapabilities: { systemPrompt: false } }, alpha), params)
  assert.deepEqual(acpSetup(params, { sessionCapabilities: { systemPrompt: {} } }, ''), params)
  assert.deepEqual(acpSetup(params, { sessionCapabilities: { systemPrompt: {} } }, alpha).systemPrompt, { mode: 'append', content: [{ type: 'text', text: alpha }] })
  pass('ACP shape fixture omits field without advertised capability and uses append only')
  console.log(JSON.stringify(counts))
} finally {
  for (const [key, value] of Object.entries(old)) {
    if (value === undefined) delete process.env[key]
    else process.env[key] = value
  }
  await rm(root, { recursive: true, force: true })
}
