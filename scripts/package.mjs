#!/usr/bin/env node
// Packages the plugin into one archive per platform, under the asset names
// Lithe Store's release tracker recognizes:
//
//   dist/svn-support-<version>-darwin.zip         Apple Silicon and Intel Macs
//   dist/svn-support-<version>-windows-x64.zip    Windows x64
//   dist/svn-support-<version>-windows-arm64.zip  Windows ARM64
//
// each with its SHA-256 next to it in <archive>.sha256. An archive holds the
// package directory and the backend that scripts/build-backend.mjs built
// beforehand into .artifacts/backend-<platform>/: bin/svn-provider (a
// universal binary) on macOS and bin/svn-provider.exe on Windows, with
// THIRD_PARTY_LICENSES.txt, README.md, LICENSE and NOTICE next to
// plugin.json. In the Windows archives plugin.json names bin/svn-provider.exe
// as the provider. All archives declare the same version, pluginAPIVersion
// and requires, as the Store requires. Nothing is downloaded at build or
// install time, and Subversion itself belongs to the user. The archives need
// POSIX zip, so they are made on macOS or Linux; `assemble` alone runs
// anywhere.
//
// Usage: node scripts/package.mjs [--expect-tag v<version>] [--platforms darwin,windows-x64,windows-arm64]

import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmodSync, cpSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { repository } from './repository.mjs';

export const pluginID = 'io.github.lithe-idea.svn-support';
const ASSET_PREFIX = 'svn-support';
const PROVIDER_PATH = 'bin/svn-provider';
export const PLATFORMS = {
  darwin: { program: 'svn-provider', builtOn: 'Linux (cargo-zigbuild + rcodesign) or macOS' },
  'windows-x64': { program: 'svn-provider.exe', builtOn: 'Linux (cargo-xwin) or Windows' },
  'windows-arm64': { program: 'svn-provider.exe', builtOn: 'Linux (cargo-xwin) or Windows' },
};

/** The platform whose backend runs on this machine, for local tests. */
export function hostPlatform() {
  if (process.platform === 'darwin') return 'darwin';
  if (process.platform === 'win32') return process.arch === 'arm64' ? 'windows-arm64' : 'windows-x64';
  throw new Error(`The plugin ships no backend for ${process.platform}.`);
}

/** Problems with the manifest and the built backends of `platforms`. */
export function check(platforms, expectedTag) {
  const manifest = JSON.parse(readFileSync(join(repository, pluginID, 'plugin.json'), 'utf8'));
  const problems = [];
  if (manifest.id !== pluginID) problems.push(`plugin.json id ${manifest.id} must equal the directory ${pluginID}`);
  if (!/^[0-9]+\.[0-9]+\.[0-9]+$/.test(manifest.version)) problems.push(`version ${manifest.version} is not MAJOR.MINOR.PATCH`);
  if (manifest.vendor?.signatureRequirement !== 'none') problems.push('vendor.signatureRequirement must be "none"');
  for (const provider of manifest.vcsProviders ?? []) {
    if (provider.launch?.kind !== 'packaged' || provider.launch.path !== PROVIDER_PATH) {
      problems.push(`vcsProviders[].launch must be {"kind": "packaged", "path": "${PROVIDER_PATH}"}`);
    }
  }
  const cargo = readFileSync(join(repository, 'backend/Cargo.toml'), 'utf8');
  const cargoVersion = /^\[package\][^[]*?^version = "([^"]+)"/ms.exec(cargo)?.[1];
  if (cargoVersion !== manifest.version) problems.push(`backend/Cargo.toml version ${cargoVersion} must equal plugin.json version ${manifest.version}`);
  if (expectedTag !== undefined && expectedTag !== `v${manifest.version}`) {
    problems.push(`tag ${expectedTag} does not match plugin.json version ${manifest.version} (expected v${manifest.version})`);
  }
  for (const platform of platforms) {
    const spec = PLATFORMS[platform];
    if (!spec) {
      problems.push(`unknown platform ${platform}; use ${Object.keys(PLATFORMS).join(', ')}`);
      continue;
    }
    for (const file of [spec.program, 'THIRD_PARTY_LICENSES.txt']) {
      if (!existsSync(join(repository, '.artifacts', `backend-${platform}`, file))) {
        problems.push(`.artifacts/backend-${platform}/${file} is missing: run node scripts/build-backend.mjs ${platform} on ${spec.builtOn}`);
      }
    }
  }
  return { manifest, problems };
}

/** Rejects symbolic links and special files, which Lithe refuses to install. */
function requireRegularTree(directory) {
  for (const name of readdirSync(directory)) {
    const path = join(directory, name);
    const info = lstatSync(path);
    if (info.isDirectory()) requireRegularTree(path);
    else if (!info.isFile()) throw new Error(`Plugin packages cannot contain symbolic links or special files: ${path}`);
  }
}

/**
 * Assembles the package directory of `platform` into `output/<plugin ID>`
 * and returns its path. The backend must already be built.
 */
export function assemble(platform, output) {
  const { program } = PLATFORMS[platform];
  const built = join(repository, '.artifacts', `backend-${platform}`);
  const root = join(output, pluginID);
  rmSync(root, { recursive: true, force: true });
  cpSync(join(repository, pluginID), root, { recursive: true, filter: (path) => !path.endsWith('.DS_Store') });
  mkdirSync(join(root, 'bin'), { recursive: true });
  cpSync(join(built, program), join(root, 'bin', program));
  // A downloaded build artifact loses its mode, and the archive keeps this one.
  chmodSync(join(root, 'bin', program), 0o755);
  cpSync(join(built, 'THIRD_PARTY_LICENSES.txt'), join(root, 'THIRD_PARTY_LICENSES.txt'));
  for (const name of ['README.md', 'LICENSE', 'NOTICE']) cpSync(join(repository, name), join(root, name));
  if (program !== 'svn-provider') {
    const manifest = JSON.parse(readFileSync(join(root, 'plugin.json'), 'utf8'));
    for (const provider of manifest.vcsProviders) provider.launch.path = `bin/${program}`;
    writeFileSync(join(root, 'plugin.json'), `${JSON.stringify(manifest, null, 2)}\n`);
  }
  requireRegularTree(root);
  return root;
}

function main() {
  const { values } = parseArgs({
    options: {
      'expect-tag': { type: 'string' },
      platforms: { type: 'string', default: Object.keys(PLATFORMS).join(',') },
    },
  });
  const platforms = values.platforms.split(',').filter(Boolean);
  const { manifest, problems } = check(platforms, values['expect-tag']);
  if (problems.length > 0) {
    for (const problem of problems) console.error(`✗ ${problem}`);
    process.exit(1);
  }
  const dist = join(repository, 'dist');
  rmSync(dist, { recursive: true, force: true });
  mkdirSync(dist, { recursive: true });
  const staging = join(repository, '.artifacts', 'package');
  for (const platform of platforms) {
    rmSync(staging, { recursive: true, force: true });
    assemble(platform, staging);
    const name = `${ASSET_PREFIX}-${manifest.version}-${platform}.zip`;
    // -X drops extra file attributes; -y stores a symbolic link as a link, so
    // Lithe refuses it instead of the archive silently carrying its target.
    execFileSync('zip', ['-qrXy', resolve(dist, name), pluginID], { cwd: staging, timeout: 60_000 });
    const sha256 = createHash('sha256').update(readFileSync(join(dist, name))).digest('hex');
    writeFileSync(join(dist, `${name}.sha256`), `${sha256}  ${name}\n`);
    console.log(`dist/${name} ${sha256}`);
  }
  rmSync(staging, { recursive: true, force: true });
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main();
