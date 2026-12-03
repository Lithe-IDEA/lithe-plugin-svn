#!/usr/bin/env node
// Prints the Core repository and the commit the backend's SDK is pinned to,
// as GitHub Actions outputs: the test harness is built from the same Core.
import { readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { coreRepository, repository } from './repository.mjs';

/** The Core commit backend/Cargo.toml pins lithe-plugin-sdk to. */
export function pinnedCoreRevision() {
  const cargo = readFileSync(join(repository, 'backend/Cargo.toml'), 'utf8');
  const revision = /^lithe-plugin-sdk\s*=\s*\{[^}]*\brev\s*=\s*"([0-9a-f]{40})"/m.exec(cargo)?.[1];
  if (!revision) throw new Error('backend/Cargo.toml must pin lithe-plugin-sdk to a full Core commit with rev = "…".');
  return revision;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  console.log(`repository=${new URL(coreRepository).pathname.slice(1)}\nrevision=${pinnedCoreRevision()}`);
}
