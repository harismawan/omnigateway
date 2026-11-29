import { describe, expect, test } from "bun:test";
import { measureCharts } from "./chart.ts";

const LAYOUT = ["clientWidth", "clientHeight", "offsetWidth", "offsetHeight"] as const;

function descriptors() {
  return LAYOUT.map((name) => Object.getOwnPropertyDescriptor(HTMLElement.prototype, name));
}

function layout(element: HTMLElement): number[] {
  return LAYOUT.map((name) => element[name]);
}

describe("measureCharts", () => {
  test("reports the given size and puts every faked measurement back", () => {
    const element = document.createElement("div");
    const before = descriptors();
    const unmeasured = layout(element);
    // happy-dom does no layout: the premise of the default, unrendered charts.
    expect(unmeasured).toEqual([0, 0, 0, 0]);
    const rect = HTMLElement.prototype.getBoundingClientRect;
    const observer = globalThis.ResizeObserver;

    const restore = measureCharts(320, 120);
    expect(layout(element)).toEqual([320, 120, 320, 120]);
    expect(element.getBoundingClientRect().width).toBe(320);
    restore();

    // A leaked getter makes every later chart in the suite render at the faked size.
    expect(descriptors()).toEqual(before);
    expect(layout(element)).toEqual(unmeasured);
    expect(HTMLElement.prototype.getBoundingClientRect).toBe(rect);
    expect(globalThis.ResizeObserver).toBe(observer);
  });
});
