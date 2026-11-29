/**
 * A client TUI under a pseudo-terminal, shared by the capture runners
 * (`codex/tui.ts`, `muse/tui.ts`, `claude/tui.ts`, `claude/login.ts`).
 *
 * Bun's own PTY (`Bun.spawn` with `terminal`), no native module: the child is
 * a session leader with the pty as its controlling terminal (only with inline
 * `terminal` options: a child spawned on a shared `Bun.Terminal` has no
 * controlling terminal, so a size cannot be set by a first process). A TUI will not
 * start until its cursor-position query (`ESC[6n`) is answered, so that is
 * answered `ESC[1;1R`; with `deviceAttributes` the device-attribute query
 * (`ESC[c`) is answered `ESC[?62;c` too. A query split across two reads is not
 * seen.
 *
 * Without `size` the window is 0x0, what an unsized pty is and what the Codex
 * and Claude runners have always captured in. Bun refuses a zero size (`cols: 0`
 * falls back to 80x24, `resize(0, 0)` throws), so bash sets it from inside the
 * child, then execs the client: `ZERO_SIZE`. Bash rewrites `PWD` and drops
 * `OLDPWD` at startup, so both are put back as the caller had them; `SHLVL` it
 * cannot leave alone, and a client started without one sees `SHLVL=0`.
 */
import { existsSync } from "node:fs";
import { join } from "node:path";
import type { Subprocess } from "bun";

const CURSOR_QUERY = "\x1b[6n";
const CURSOR_REPLY = "\x1b[1;1R";
const ATTRIBUTES_QUERY = "\x1b[c";
const ATTRIBUTES_REPLY = "\x1b[?62;c";

/** `bash -c` script: `$0` is the client's argv0, then two (state, value) pairs, then argv. */
const ZERO_SIZE = `stty rows 0 cols 0 || exit 1
put() { if [ "$2" = set ]; then export "$1=$3"; else unset "$1"; fi; }
put PWD "$1" "$2"; put OLDPWD "$3" "$4"; shift 4
exec -a "$0" "$@"`;

const kept = (value: string | undefined): [string, string] =>
  value === undefined ? ["unset", ""] : ["set", value];

export type TuiOptions = {
  bin: string;
  /** What the client sees as `argv[0]`. */
  argv0: string;
  args: string[];
  cwd: string;
  env: Record<string, string | undefined>;
  size?: { rows: number; cols: number };
  deviceAttributes: boolean;
  /** Every read from the terminal, before any query in it is answered. */
  onData?: (data: Uint8Array) => void;
};

export type Tui = {
  write(data: string): void;
  /** Resolves after `seconds`, or earlier when the terminal closes. */
  until(seconds: number): Promise<void>;
  /** SIGTERM to the client; a client already gone is not an error. */
  stop(): void;
};

export function startTui(options: TuiOptions): Tui {
  let closed: () => void = () => {};
  const ended = new Promise<void>((resolve) => {
    closed = resolve;
  });
  const argv =
    options.size === undefined
      ? [
          "bash",
          "-c",
          ZERO_SIZE,
          options.argv0,
          ...kept(options.env.PWD),
          ...kept(options.env.OLDPWD),
          options.bin,
          ...options.args,
        ]
      : [options.bin, ...options.args];
  const child: Subprocess = Bun.spawn(argv, {
    ...(options.size === undefined ? {} : { argv0: options.argv0 }),
    cwd: options.cwd,
    env: options.env,
    terminal: {
      ...(options.size ?? {}),
      data(terminal, data) {
        options.onData?.(data);
        const text = Buffer.from(data.buffer, data.byteOffset, data.byteLength);
        if (text.includes(CURSOR_QUERY)) terminal.write(CURSOR_REPLY);
        if (options.deviceAttributes && text.includes(ATTRIBUTES_QUERY))
          terminal.write(ATTRIBUTES_REPLY);
      },
      exit() {
        closed();
      },
    },
  });
  return {
    write(data) {
      child.terminal?.write(data);
    },
    until(seconds) {
      return Promise.race([Bun.sleep(seconds * 1000), ended]);
    },
    stop() {
      try {
        child.kill("SIGTERM");
      } catch {}
    },
  };
}

/** A seconds argument, or `fallback` when absent; anything else exits. */
export function seconds(arg: string | undefined, fallback?: number): number {
  if (arg === undefined && fallback !== undefined) return fallback;
  const value = Number(arg);
  if (arg === undefined || arg.trim() === "" || Number.isNaN(value)) {
    console.error(`not a number of seconds: ${arg}`);
    process.exit(1);
  }
  return value;
}

/** The env files Bun loads from the cwd into `process.env` unless run with `--no-env-file`. */
const BUN_ENV_FILES = [".env", ".env.local"].concat(
  ["development", "production", "test"].flatMap((mode) => [`.env.${mode}`, `.env.${mode}.local`]),
);

/**
 * The environment with `TERM=xterm-256color`; exits when a named variable is empty.
 *
 * Refuses to run when Bun may have merged an env file into `process.env`: the client would
 * inherit it (an `OMNI_*` secret, a provider key that changes what it sends), which the
 * procedures' `env -i` exists to prevent. Run with `bun --no-env-file`.
 */
export function tuiEnv(required: string[]): Record<string, string | undefined> {
  const loaded = process.execArgv.includes("--no-env-file")
    ? []
    : BUN_ENV_FILES.filter((name) => existsSync(join(process.cwd(), name)));
  if (loaded.length > 0) {
    console.error(
      `${loaded.join(", ")} in ${process.cwd()} would reach the client: run with bun --no-env-file`,
    );
    process.exit(1);
  }
  for (const name of required) {
    if (!process.env[name]) {
      console.error(`${name} must be set`);
      process.exit(1);
    }
  }
  return { ...process.env, TERM: "xterm-256color" };
}
