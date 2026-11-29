/**
 * How `gateway.ts` reads its two child reports (oha's result file, the
 * verifier's stdout) and decides whether a result may show performance numbers.
 */
import type { Subprocess } from "bun";

/** Failed observations expose diagnostics, never performance numbers. */
export function showPerformance(matrix: boolean, classification?: string): boolean {
  return !matrix || classification === "supported";
}

/** Explicit output file is flushed before SQLite; stdout is buffered until exit. */
export async function readOhaReport<T>(
  file: string,
  exited: Promise<number>,
  ready: (report: T) => void,
): Promise<T> {
  let ended = false;
  void exited.then(() => {
    ended = true;
  });
  for (;;) {
    let report: T | undefined;
    try {
      report = await Bun.file(file).json();
    } catch {}
    if (report !== undefined) {
      ready(report);
      return report;
    }
    if (ended) throw Error("oha exited without complete report");
    await Bun.sleep(2);
  }
}

export async function collectVerifierReport(child: Subprocess) {
  try {
    const text = await new Response(child.stdout as ReadableStream).text();
    await child.exited;
    const report = JSON.parse(text);
    if (
      !report ||
      !Number.isFinite(report.requests) ||
      !Array.isArray(report.errors) ||
      !report.errors.every((error: unknown) => typeof error === "string")
    )
      throw Error("invalid report");
    return report as { requests: number; errors: string[]; rate: number };
  } catch {
    return { requests: 0, errors: ["verifier produced no report"], rate: 4 };
  }
}
