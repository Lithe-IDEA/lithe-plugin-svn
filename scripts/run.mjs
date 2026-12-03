import { execFile } from 'node:child_process';

/**
 * Runs `command` with `args` and resolves to its exit code and output; it
 * never rejects for a failed command. The process is killed after
 * `timeoutMs`, and output beyond `maxOutputBytes` marks the result truncated.
 */
export function run(command, args, { timeoutMs, maxOutputBytes = 8 * 1024 * 1024, cwd } = {}) {
  return new Promise((resolve) => {
    execFile(command, args, { cwd, timeout: timeoutMs, maxBuffer: maxOutputBytes, encoding: 'utf8', windowsHide: true },
      (error, stdout, stderr) => {
        const truncated = error?.code === 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER';
        const exitCode = error ? (typeof error.code === 'number' ? error.code : null) : 0;
        resolve({ exitCode, stdout: stdout ?? '', stderr: (stderr ?? '') + (error && exitCode === null && !truncated ? String(error.message) : ''), truncated });
      });
  });
}
