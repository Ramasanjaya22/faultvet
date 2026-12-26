#!/usr/bin/env node
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import process from 'node:process';

const dirArg = process.argv[2];
if (!dirArg) {
  console.error('usage: publish-npm.mjs <dist/npm>');
  process.exit(2);
}

const npmDir = path.resolve(dirArg);
const token = process.env.NODE_AUTH_TOKEN;
if (!token) {
  console.log('::warning::NPM_TOKEN is not configured; skipping npm publish. Release assets are still attached.');
  process.exit(0);
}

const packageDirs = fs
  .readdirSync(npmDir)
  .map((name) => path.join(npmDir, name))
  .filter((dir) => fs.existsSync(path.join(dir, 'package.json')))
  .sort((a, b) => {
    // Publish platform packages first; faultvet's optionalDependencies point at them.
    const aMain = path.basename(a) === 'faultvet' ? 1 : 0;
    const bMain = path.basename(b) === 'faultvet' ? 1 : 0;
    return aMain - bMain || a.localeCompare(b);
  });

const userconfig = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'faultvet-npmrc-')), '.npmrc');
fs.writeFileSync(userconfig, `//registry.npmjs.org/:_authToken=${token}\n`);
const env = { ...process.env, NPM_CONFIG_USERCONFIG: userconfig };

for (const dir of packageDirs) {
  const pkg = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'));
  const spec = `${pkg.name}@${pkg.version}`;
  let exists = false;
  try {
    execFileSync('npm', ['view', spec, 'version', '--silent'], { env, stdio: ['ignore', 'pipe', 'ignore'] });
    exists = true;
  } catch {
    exists = false;
  }
  if (exists) {
    console.log(`${spec} already on npm; skipping`);
    continue;
  }
  console.log(`publishing ${spec}`);
  execFileSync('npm', ['publish', '--access', 'public'], { cwd: dir, env, stdio: 'inherit' });
}
fs.rmSync(path.dirname(userconfig), { recursive: true, force: true });
