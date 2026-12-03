import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

/** The repository root. */
export const repository = join(dirname(fileURLToPath(import.meta.url)), '..');

/** The Core repository the backend's SDK and the test harness come from. */
export const coreRepository = 'https://github.com/Lithe-IDEA/Lithe-core-rust';
