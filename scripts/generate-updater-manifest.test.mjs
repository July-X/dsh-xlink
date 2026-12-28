import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import test from 'node:test';
import { basename, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  buildReleaseMetadata,
  collectReleaseAssets,
  releaseNotes,
  selectReleaseAssets,
  walkFiles,
} from './generate-updater-manifest.mjs';

function withArtifacts(callback, { includeArm64 = true } = {}) {
  const root = mkdtempSync(join(process.cwd(), '.release-manifest-test-'));
  try {
    const mac = join(root, 'macos');
    const windows = join(root, 'windows');
    mkdirSync(mac);
    mkdirSync(windows);
    writeFileSync(join(mac, 'dsh-xlink_0.1.2-rc.5_x64.dmg'), 'dmg');
    writeFileSync(join(mac, 'dsh-xlink_0.1.2-rc.5_x64.app.tar.gz'), 'tar');
    writeFileSync(join(mac, 'dsh-xlink_0.1.2-rc.5_x64.app.tar.gz.sig'), 'mac-signature\n');
    if (includeArm64) {
      writeFileSync(join(mac, 'dsh-xlink_0.1.2-rc.5_aarch64.dmg'), 'dmg');
      writeFileSync(join(mac, 'dsh-xlink_0.1.2-rc.5_aarch64.app.tar.gz'), 'tar');
      writeFileSync(join(mac, 'dsh-xlink_0.1.2-rc.5_aarch64.app.tar.gz.sig'), 'mac-arm-signature\n');
    }
    writeFileSync(join(windows, 'dsh-xlink_0.1.2-rc.5_x64-setup.exe.sig'), 'win-signature\n');
    // 清单只需要安装包文件名；测试无需落盘一个内容无效的可执行文件。
    const installer = join(windows, 'dsh-xlink_0.1.2-rc.5_x64-setup.exe');
    return callback(root, [...walkFiles(root), installer]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test('release notes cover supported platforms and the Apple Silicon pause, without legacy upgrade warnings', () => {
  const notes = releaseNotes('0.7.1');
  assert.match(notes, /^## dsh-xlink v0\.7\.1$/m);
  assert.match(notes, /Intel macOS/);
  assert.match(notes, /Windows x86_64/);
  assert.match(notes, /Apple Silicon（arm64）构建暂时关闭/);
  assert.doesNotMatch(notes, /从旧版本升级|共享存储|≤0\.1\.2|端口被占用/);
});

test('omits Apple Silicon assets and platform keys when arm64 builds are disabled', () => {
  withArtifacts(
    (_root, files) => {
      const assets = selectReleaseAssets(files, '0.1.2-rc.5');
      const metadata = buildReleaseMetadata({
        version: '0.1.2-rc.5',
        tag: 'desktop-v0.1.2-rc.5',
        repository: 'July-X/dsh-xlink',
        assets,
        pubDate: '2026-08-30T00:00:00.000Z',
      });
      assert.deepEqual(Object.keys(metadata.platforms), [
        'darwin-x86_64',
        'darwin-x86_64-app',
        'windows-x86_64',
        'windows-x86_64-nsis',
      ]);
      assert.match(metadata.notes, /Apple Silicon（arm64）构建暂时关闭/);
    },
    { includeArm64: false },
  );
});

test('selects updater assets by name and emits the expected platform keys', () => {
  withArtifacts((_root, files) => {
    const assets = selectReleaseAssets(files, '0.1.2-rc.5');
    const metadata = buildReleaseMetadata({
      version: '0.1.2-rc.5',
      tag: 'desktop-v0.1.2-rc.5',
      repository: 'July-X/dsh-xlink',
      assets,
      pubDate: '2026-08-30T00:00:00.000Z',
    });

    assert.deepEqual(Object.keys(metadata.platforms), [
      'darwin-x86_64',
      'darwin-x86_64-app',
      'darwin-aarch64',
      'darwin-aarch64-app',
      'windows-x86_64',
      'windows-x86_64-nsis',
    ]);
    assert.equal(metadata.platforms['darwin-x86_64'].signature, 'mac-signature');
    assert.equal(
      metadata.platforms['darwin-x86_64-app'].url,
      metadata.platforms['darwin-x86_64'].url,
    );
    assert.equal(metadata.platforms['darwin-aarch64'].signature, 'mac-arm-signature');
    assert.equal(
      metadata.platforms['darwin-aarch64-app'].url,
      metadata.platforms['darwin-aarch64'].url,
    );
    assert.equal(metadata.platforms['windows-x86_64'].signature, 'win-signature');
    assert.equal(
      metadata.platforms['windows-x86_64-nsis'].url,
      metadata.platforms['windows-x86_64'].url,
    );
    assert.match(
      metadata.platforms['darwin-x86_64'].url,
      /releases\/download\/desktop-v0\.1\.2-rc\.5\/dsh-xlink_0\.1\.2-rc\.5_x64\.app\.tar\.gz$/,
    );
    assert.match(
      metadata.platforms['darwin-aarch64'].url,
      /releases\/download\/desktop-v0\.1\.2-rc\.5\/dsh-xlink_0\.1\.2-rc\.5_aarch64\.app\.tar\.gz$/,
    );
    assert.match(
      metadata.platforms['windows-x86_64'].url,
      /releases\/download\/desktop-v0\.1\.2-rc\.5\/dsh-xlink_0\.1\.2-rc\.5_x64-setup\.exe$/,
    );
  });
});

test('walks nested files without treating directories as assets or creating executable fixtures', () => {
  withArtifacts((root) => {
    mkdirSync(join(root, 'ignored.dmg'));
    assert.deepEqual(walkFiles(root).map((path) => basename(path)).sort(), [
      'dsh-xlink_0.1.2-rc.5_aarch64.app.tar.gz',
      'dsh-xlink_0.1.2-rc.5_aarch64.app.tar.gz.sig',
      'dsh-xlink_0.1.2-rc.5_aarch64.dmg',
      'dsh-xlink_0.1.2-rc.5_x64-setup.exe.sig',
      'dsh-xlink_0.1.2-rc.5_x64.app.tar.gz',
      'dsh-xlink_0.1.2-rc.5_x64.app.tar.gz.sig',
      'dsh-xlink_0.1.2-rc.5_x64.dmg',
    ]);
    assert.throws(
      () => collectReleaseAssets(root, '0.1.2-rc.5'),
      /Windows installer must contain exactly one file, found 0/,
    );
  });
});

test('rejects duplicate release assets instead of publishing an ambiguous manifest', () => {
  withArtifacts((root) => {
    writeFileSync(join(root, 'macos', 'second-0.1.2-rc.5_x64.dmg'), 'dmg');
    assert.throws(
      () => collectReleaseAssets(root, '0.1.2-rc.5'),
      /macOS x86_64 DMG must contain exactly one file, found 2/,
    );
  });
});

test('rejects duplicate installers and missing signatures using in-memory paths', () => {
  withArtifacts((root, files) => {
    assert.throws(
      () => selectReleaseAssets([...files, join(root, 'second-0.1.2-rc.5-setup.exe')], '0.1.2-rc.5'),
      /Windows installer must contain exactly one file, found 2/,
    );
    assert.throws(
      () => selectReleaseAssets(files.filter((path) => !path.endsWith('-setup.exe.sig')), '0.1.2-rc.5'),
      /Windows installer signature must contain exactly one file, found 0/,
    );
    assert.throws(
      () => selectReleaseAssets(files.filter((path) => !path.endsWith('_aarch64.app.tar.gz.sig')), '0.1.2-rc.5'),
      /macOS aarch64 updater signature must contain exactly one file, found 0/,
    );
    assert.throws(
      () => selectReleaseAssets(files, '0.1.2-rc.6'),
      /release asset does not contain version 0\.1\.2-rc\.6/,
    );
  });
});

test('rejects macOS assets outside the two supported architectures', () => {
  withArtifacts((root, files) => {
    assert.throws(
      () => selectReleaseAssets([...files, join(root, 'macos', 'dsh-xlink_0.1.2-rc.5_arm64.dmg')], '0.1.2-rc.5'),
      /unexpected macOS release asset: dsh-xlink_0\.1\.2-rc\.5_arm64\.dmg/,
    );
  });
});

test('CLI writes and reports both macOS architectures', () => {
  withArtifacts((root) => {
    writeFileSync(join(root, 'windows', 'dsh-xlink_0.1.2-rc.5_x64-setup.exe'), 'installer');
    const result = spawnSync(
      process.execPath,
      [
        fileURLToPath(new URL('./generate-updater-manifest.mjs', import.meta.url)),
        '--artifacts-dir',
        root,
        '--version',
        '0.1.2-rc.5',
        '--tag',
        'desktop-v0.1.2-rc.5',
        '--repository',
        'July-X/dsh-xlink',
        '--manifest',
        join(root, 'latest.json'),
        '--notes',
        join(root, 'release-notes.md'),
      ],
      { encoding: 'utf8' },
    );
    assert.equal(result.status, 0, result.stderr);
    assert.match(result.stdout, /dsh-xlink_0\.1\.2-rc\.5_aarch64\.dmg/);
    assert.match(result.stdout, /dsh-xlink_0\.1\.2-rc\.5_x64\.dmg/);
    const manifest = JSON.parse(readFileSync(join(root, 'latest.json'), 'utf8'));
    assert.match(manifest.platforms['darwin-aarch64'].url, /_aarch64\.app\.tar\.gz$/);
  });
});
