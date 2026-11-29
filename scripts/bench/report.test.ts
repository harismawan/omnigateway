import { expect, test } from "bun:test";
import { rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { collectVerifierReport, readOhaReport, showPerformance } from "./report";

test("failed matrix observations cannot print performance", () => {
  expect(showPerformance(true, "failed")).toBe(false);
  expect(showPerformance(true, "unsupported")).toBe(false);
  expect(showPerformance(true, "supported")).toBe(true);
  expect(showPerformance(false)).toBe(true);
});

test("complete report file sampled before process exit", async () => {
  const path = join(tmpdir(), `oha-report-${crypto.randomUUID()}.json`);
  let exit: (n: number) => void = () => {};
  const exited = new Promise<number>((r) => {
    exit = r;
  });
  let observed = false;
  try {
    await Bun.write(path, '{"summary":');
    const pending = readOhaReport(path, exited, () => {
      observed = true;
    });
    await Bun.sleep(10);
    expect(observed).toBe(false);
    await Bun.write(path, '{"summary":{"total":2}}');
    await pending;
    expect(observed).toBe(true);
  } finally {
    exit(0);
    rmSync(path, { force: true });
  }
});

test("silent verifier exit becomes a diagnostic rather than an exception", async () => {
  const child = Bun.spawn(["bun", "-e", "process.exit(0)"], { stdout: "pipe" });
  const report = await collectVerifierReport(child);
  expect(report.requests).toBe(0);
  expect(report.errors).toContain("verifier produced no report");
});
