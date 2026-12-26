#!/usr/bin/env node
'use strict';

const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const VERSION = require('../package.json').version;

function isMusl() {
  if (process.platform !== 'linux') return false;
  try {
    const report = process.report && process.report.getReport();
    return !(report && report.header && report.header.glibcVersionRuntime);
  } catch {
    return false;
  }
}

function packageCandidates() {
  const candidates = [];
  const { platform, arch } = process;

  if (platform === 'linux' && (arch === 'x64' || arch === 'arm64')) {
    const libc = isMusl() ? 'musl' : 'gnu';
    const other = libc === 'musl' ? 'gnu' : 'musl';
    candidates.push(`faultvet-linux-${arch}-${libc}`);
    candidates.push(`faultvet-linux-${arch}-${other}`);
  } else if (platform === 'darwin' && (arch === 'x64' || arch === 'arm64')) {
    candidates.push(`faultvet-darwin-${arch}`);
  } else if (platform === 'win32' && arch === 'x64') {
    candidates.push('faultvet-win32-x64-msvc');
  }

  return candidates;
}

function findBinary() {
  const exe = process.platform === 'win32' ? 'faultvet.exe' : 'faultvet';
  for (const pkg of packageCandidates()) {
    try {
      const root = path.dirname(require.resolve(`${pkg}/package.json`));
      const bin = path.join(root, 'bin', exe);
      if (fs.existsSync(bin)) return bin;
    } catch {
      // The optional dependency for this platform is not installed; try the next candidate.
    }
  }
  return null;
}

const binary = findBinary();
if (!binary) {
  const libc = process.platform === 'linux' ? ` (${isMusl() ? 'musl' : 'glibc'})` : '';
  process.stderr.write(
    `faultvet v${VERSION}: no prebuilt binary for ${process.platform}-${process.arch}${libc}.\n` +
      'Supported: Linux x64/arm64 (glibc or musl), macOS x64/arm64, Windows x64.\n' +
      'If optional dependencies were skipped, reinstall with: npm install -g faultvet --include=optional\n' +
      'Or build from source: https://github.com/Ramasanjaya22/faultvet#look-before-it-leaves\n'
  );
  process.exit(1);
}

const result = spawnSync(binary, process.argv.slice(2), { stdio: 'inherit' });
if (result.error) {
  process.stderr.write(`faultvet: could not run ${binary}: ${result.error.message}\n`);
  process.exit(1);
}
if (result.signal) {
  const signal = os.constants.signals[result.signal] || 0;
  process.exit(128 + signal);
}
process.exit(result.status === null ? 1 : result.status);
