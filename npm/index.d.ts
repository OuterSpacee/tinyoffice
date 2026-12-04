export interface RunOptions {
  /** Work in memory: file name -> contents. Files written by the command are added. */
  files?: Record<string, string | Uint8Array | ArrayBuffer>;
  /** Contents for the input path '-'. */
  stdin?: string | Uint8Array;
  /** Spreadsheet serial number used for NOW() and TODAY(). */
  now?: number;
  /** Write output straight to this process's stdout/stderr. */
  inherit?: boolean;
}

export interface RunResult {
  code: number;
  stdout: string;
  stdoutBytes: Uint8Array;
  stderr: string;
  files?: Record<string, string | Uint8Array | ArrayBuffer>;
}

/** Run a command line, e.g. run(['convert', 'a.docx', 'a.pdf']). */
export function run(args: string[], options?: RunOptions): RunResult;

/** Convert bytes between formats in memory; throws on failure. */
export function convert(
  input: string | Uint8Array | ArrayBuffer,
  options: { from: string; to: string; [flag: string]: string | number | boolean | undefined }
): Uint8Array;

/** Serve MCP over stdin/stdout. */
export function serveMcp(): void;

export const version: string;
