#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import zlib from 'node:zlib';
import path from 'node:path';
import process from 'node:process';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');

const PLATFORMS = [
  {
    target: 'x86_64-unknown-linux-gnu',
    pkg: 'faultvet-linux-x64-gnu',
    os: 'linux',
    cpu: 'x64',
    libc: 'glibc',
    label: 'Linux x64 (glibc)',
    exe: 'faultvet',
  },
  {
    target: 'aarch64-unknown-linux-gnu',
    pkg: 'faultvet-linux-arm64-gnu',
    os: 'linux',
    cpu: 'arm64',
    libc: 'glibc',
    label: 'Linux arm64 (glibc)',
    exe: 'faultvet',
  },
  {
    target: 'x86_64-unknown-linux-musl',
    pkg: 'faultvet-linux-x64-musl',
    os: 'linux',
    cpu: 'x64',
    libc: 'musl',
    label: 'Linux x64 (musl)',
    exe: 'faultvet',
  },
  {
    target: 'aarch64-unknown-linux-musl',
    pkg: 'faultvet-linux-arm64-musl',
    os: 'linux',
    cpu: 'arm64',
    libc: 'musl',
    label: 'Linux arm64 (musl)',
    exe: 'faultvet',
  },
  {
    target: 'x86_64-apple-darwin',
    pkg: 'faultvet-darwin-x64',
    os: 'darwin',
    cpu: 'x64',
    label: 'macOS x64',
    exe: 'faultvet',
  },
  {
    target: 'aarch64-apple-darwin',
    pkg: 'faultvet-darwin-arm64',
    os: 'darwin',
    cpu: 'arm64',
    label: 'macOS arm64',
    exe: 'faultvet',
  },
  {
    target: 'x86_64-pc-windows-msvc',
    pkg: 'faultvet-win32-x64-msvc',
    os: 'win32',
    cpu: 'x64',
    label: 'Windows x64',
    exe: 'faultvet.exe',
  },
];

function parseArgs(argv) {
  const args = { tag: null, binDir: null, outDir: null, pack: false };
  for (let i = 0; i < argv.length; i += 1) {
    const item = argv[i];
    if (item === '--pack') args.pack = true;
    else if (item === '--tag') args.tag = argv[++i];
    else if (item === '--bin-dir') args.binDir = argv[++i];
    else if (item === '--out-dir') args.outDir = argv[++i];
    else throw new Error(`unknown argument: ${item}`);
  }
  if (!args.binDir || !args.outDir) {
    throw new Error('usage: package-release.mjs --bin-dir <dir> --out-dir <dir> [--tag vX.Y.Z] [--pack]');
  }
  return args;
}

function packageMetadata(platform, version, mainPkg) {
  const pkg = {
    name: platform.pkg,
    version,
    description: `faultvet ${version} binary for ${platform.label}.`,
    license: mainPkg.license,
    repository: mainPkg.repository,
    homepage: mainPkg.homepage,
    bugs: mainPkg.bugs,
    os: [platform.os],
    cpu: [platform.cpu],
    files: ['bin/', 'README.md', 'LICENSE'],
  };
  if (platform.libc) pkg.libc = [platform.libc];
  return pkg;
}

const CRC_TABLE = new Uint32Array(256);
for (let n = 0; n < 256; n += 1) {
  let c = n;
  for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  CRC_TABLE[n] = c >>> 0;
}

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function dosDateTime(date) {
  const year = Math.max(1980, date.getFullYear());
  return {
    time: ((date.getHours() & 0x1f) << 11) | ((date.getMinutes() & 0x3f) << 5) | ((Math.floor(date.getSeconds() / 2)) & 0x1f),
    date: (((year - 1980) & 0x7f) << 9) | (((date.getMonth() + 1) & 0x0f) << 5) | (date.getDate() & 0x1f),
  };
}

function writeZip(archive, entries) {
  const chunks = [];
  const central = [];
  let offset = 0;
  for (const entry of entries) {
    const data = fs.readFileSync(entry.file);
    const name = Buffer.from(entry.name, 'utf8');
    const compressed = zlib.deflateRawSync(data, { level: 9 });
    const method = compressed.length < data.length ? 8 : 0;
    const payload = method === 8 ? compressed : data;
    const checksum = crc32(data);
    const stamp = dosDateTime(fs.statSync(entry.file).mtime);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0, 6);
    local.writeUInt16LE(method, 8);
    local.writeUInt16LE(stamp.time, 10);
    local.writeUInt16LE(stamp.date, 12);
    local.writeUInt32LE(checksum, 14);
    local.writeUInt32LE(payload.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(name.length, 26);
    local.writeUInt16LE(0, 28);
    chunks.push(local, name, payload);

    const dir = Buffer.alloc(46);
    dir.writeUInt32LE(0x02014b50, 0);
    dir.writeUInt16LE(0x031e, 4);
    dir.writeUInt16LE(20, 6);
    dir.writeUInt16LE(0, 8);
    dir.writeUInt16LE(method, 10);
    dir.writeUInt16LE(stamp.time, 12);
    dir.writeUInt16LE(stamp.date, 14);
    dir.writeUInt32LE(checksum, 16);
    dir.writeUInt32LE(payload.length, 20);
    dir.writeUInt32LE(data.length, 24);
    dir.writeUInt16LE(name.length, 28);
    dir.writeUInt16LE(0, 30);
    dir.writeUInt16LE(0, 32);
    dir.writeUInt16LE(0, 34);
    dir.writeUInt16LE(0, 36);
    dir.writeUInt32LE((entry.mode & 0xffff) << 16, 38);
    dir.writeUInt32LE(offset, 42);
    central.push(dir, name);
    offset += local.length + name.length + payload.length;
  }
  const centralSize = central.reduce((sum, chunk) => sum + chunk.length, 0);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(0, 4);
  end.writeUInt16LE(0, 6);
  end.writeUInt16LE(entries.length, 8);
  end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(centralSize, 12);
  end.writeUInt32LE(offset, 16);
  end.writeUInt16LE(0, 20);
  fs.writeFileSync(archive, Buffer.concat([...chunks, ...central, end]));
}

function writeJson(file, value) {
  fs.writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
}

function sha256(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

function main() {
  const args = parseArgs(process.argv.slice(2));
  const binDir = path.resolve(args.binDir);
  const outDir = path.resolve(args.outDir);
  const cargoToml = fs.readFileSync(path.join(root, 'Cargo.toml'), 'utf8');
  const cargoVersion = cargoToml.match(/\[package\][\s\S]*?\nversion = "([^"]+)"/)?.[1];
  if (!cargoVersion) throw new Error('could not read package version from Cargo.toml');

  const tag = args.tag ? args.tag : `v${cargoVersion}`;
  const version = tag.replace(/^v/, '');
  if (version !== cargoVersion) {
    throw new Error(`tag ${tag} does not match Cargo.toml version ${cargoVersion}`);
  }

  const mainSource = path.join(root, 'npm/faultvet');
  const mainPkg = JSON.parse(fs.readFileSync(path.join(mainSource, 'package.json'), 'utf8'));
  const readme = path.join(root, 'README.md');
  const license = path.join(root, 'LICENSE');

  const npmDir = path.join(outDir, 'npm');
  const releaseDir = path.join(outDir, 'release');
  const stageDir = path.join(outDir, '.stage');
  const tarballDir = path.join(outDir, 'tarballs');
  for (const dir of [npmDir, releaseDir, stageDir, tarballDir]) fs.rmSync(dir, { recursive: true, force: true });
  for (const dir of [npmDir, releaseDir, stageDir]) fs.mkdirSync(dir, { recursive: true });

  // Platform binaries: archive for the GitHub Release and an npm package.
  for (const platform of PLATFORMS) {
    const binary = path.join(binDir, platform.target, platform.exe);
    if (!fs.existsSync(binary) || fs.statSync(binary).size === 0) {
      throw new Error(`missing or empty binary for ${platform.target}: ${binary}`);
    }

    const stage = path.join(stageDir, platform.target);
    fs.mkdirSync(stage, { recursive: true });
    const stagedBinary = path.join(stage, platform.exe);
    fs.copyFileSync(binary, stagedBinary);
    fs.chmodSync(stagedBinary, 0o755);
    fs.copyFileSync(readme, path.join(stage, 'README.md'));
    fs.copyFileSync(license, path.join(stage, 'LICENSE'));

    const archiveExt = platform.os === 'win32' ? 'zip' : 'tar.gz';
    const archive = path.join(releaseDir, `faultvet-${tag}-${platform.target}.${archiveExt}`);
    const files = [platform.exe, 'README.md', 'LICENSE'];
    if (archiveExt === 'zip') {
      writeZip(archive, files.map((name) => ({ name, file: path.join(stage, name), mode: name === platform.exe ? 0o755 : 0o644 })));
    } else {
      execFileSync('tar', ['-czf', archive, '-C', stage, ...files]);
    }

    const pkgDir = path.join(npmDir, platform.pkg);
    const pkgBinDir = path.join(pkgDir, 'bin');
    fs.mkdirSync(pkgBinDir, { recursive: true });
    const pkgBinary = path.join(pkgBinDir, platform.exe);
    fs.copyFileSync(binary, pkgBinary);
    fs.chmodSync(pkgBinary, 0o755);
    fs.copyFileSync(license, path.join(pkgDir, 'LICENSE'));
    fs.writeFileSync(
      path.join(pkgDir, 'README.md'),
      `# ${platform.pkg}\n\nPrebuilt faultvet binary for ${platform.label}.\n\n` +
        'This package is installed as an optional dependency of [`faultvet`](https://www.npmjs.com/package/faultvet).\n'
    );
    writeJson(path.join(pkgDir, 'package.json'), packageMetadata(platform, version, mainPkg));
  }

  // Launcher package: resolves the matching platform package at runtime.
  const mainDir = path.join(npmDir, 'faultvet');
  fs.cpSync(mainSource, mainDir, { recursive: true });
  fs.chmodSync(path.join(mainDir, 'bin/faultvet.js'), 0o755);
  fs.copyFileSync(license, path.join(mainDir, 'LICENSE'));
  const publishedPkg = {
    ...mainPkg,
    version,
    optionalDependencies: Object.fromEntries(PLATFORMS.map((p) => [p.pkg, version])),
  };
  writeJson(path.join(mainDir, 'package.json'), publishedPkg);

  const archiveNames = fs
    .readdirSync(releaseDir)
    .filter((name) => name.endsWith('.zip') || name.endsWith('.tar.gz'))
    .sort();
  fs.writeFileSync(
    path.join(releaseDir, 'SHA256SUMS'),
    archiveNames.map((name) => `${sha256(path.join(releaseDir, name))}  ${name}`).join('\n') + '\n'
  );

  if (args.pack) {
    fs.mkdirSync(tarballDir, { recursive: true });
    const packageDirs = [
      ...PLATFORMS.map((p) => path.join(npmDir, p.pkg)),
      mainDir,
    ];
    for (const dir of packageDirs) {
      execFileSync('npm', ['pack', '--pack-destination', tarballDir, '--silent'], { cwd: dir, stdio: ['ignore', 'inherit', 'inherit'] });
    }
  }

  const assets = [...archiveNames, 'SHA256SUMS'];
  console.log(`packaged faultvet ${tag} for ${PLATFORMS.length} targets`);
  console.log(`release assets (${assets.length}): ${assets.join(', ')}`);
  console.log(`npm packages (${PLATFORMS.length + 1}): ${PLATFORMS.map((p) => p.pkg).join(', ')}, faultvet`);
  if (args.pack) console.log(`npm tarballs: ${tarballDir}`);
}

main();
