// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import {
	applyReduceTransparencyAttribute,
	effectiveReduceTransparency,
	isReduceTransparencyChoice,
	REDUCE_TRANSPARENCY_ATTRIBUTE,
	readRememberedSystemValue,
	rememberSystemValue,
} from "../reduceTransparency";

describe("effectiveReduceTransparency", () => {
	it("follows the computer on System", () => {
		expect(effectiveReduceTransparency("system", true)).toBe(true);
		expect(effectiveReduceTransparency("system", false)).toBe(false);
	});

	it("treats an unknown system answer (Linux, not yet asked) as off", () => {
		expect(effectiveReduceTransparency("system", null)).toBe(false);
	});

	it("On and Off override the computer", () => {
		for (const system of [true, false, null]) {
			expect(effectiveReduceTransparency("on", system)).toBe(true);
			expect(effectiveReduceTransparency("off", system)).toBe(false);
		}
	});
});

describe("isReduceTransparencyChoice", () => {
	it("accepts the three choices only", () => {
		expect(isReduceTransparencyChoice("system")).toBe(true);
		expect(isReduceTransparencyChoice("on")).toBe(true);
		expect(isReduceTransparencyChoice("off")).toBe(true);
		expect(isReduceTransparencyChoice(true)).toBe(false);
		expect(isReduceTransparencyChoice("auto")).toBe(false);
		expect(isReduceTransparencyChoice(undefined)).toBe(false);
	});
});

describe("applyReduceTransparencyAttribute", () => {
	afterEach(() => applyReduceTransparencyAttribute(false));

	it("marks and unmarks the root element", () => {
		const root = document.documentElement;
		applyReduceTransparencyAttribute(true);
		expect(root.hasAttribute(REDUCE_TRANSPARENCY_ATTRIBUTE)).toBe(true);
		applyReduceTransparencyAttribute(true);
		expect(root.hasAttribute(REDUCE_TRANSPARENCY_ATTRIBUTE)).toBe(true);
		applyReduceTransparencyAttribute(false);
		expect(root.hasAttribute(REDUCE_TRANSPARENCY_ATTRIBUTE)).toBe(false);
	});
});

describe("remembered system value", () => {
	afterEach(() => localStorage.clear());

	it("is null until remembered, then reads back", () => {
		expect(readRememberedSystemValue()).toBeNull();
		rememberSystemValue(true);
		expect(readRememberedSystemValue()).toBe(true);
		rememberSystemValue(false);
		expect(readRememberedSystemValue()).toBe(false);
	});
});
