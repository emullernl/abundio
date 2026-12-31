import { act } from "react";

/** Each tab this wide, side by side from x = 0, in a bar of 38 high. */
export const TAB_WIDTH = 100;

/** Gives the tabs of the bar in `host` a place, as they now stand: jsdom has
 *  no layout. The strip and the bar around it span them all. */
export function layOutTabs(host: HTMLElement, attribute: string): void {
	const rect = (el: Element, at: () => [number, number]) => {
		el.getBoundingClientRect = () => {
			const [left, width] = at();
			return new DOMRect(left, 0, width, 38);
		};
	};
	const tabs = Array.from(host.querySelectorAll(`[${attribute}]`));
	const strip = tabs[0].parentElement as HTMLElement;
	for (const tab of tabs) {
		rect(tab, () => [
			Array.from(strip.children).indexOf(tab) * TAB_WIDTH,
			TAB_WIDTH,
		]);
	}
	const whole = (): [number, number] => [0, strip.children.length * TAB_WIDTH];
	rect(strip, whole);
	rect(strip.parentElement as HTMLElement, whole);
}

/** Sends a mouse event with the main button, at `x` on the bar. */
export function mouse(
	target: EventTarget,
	type: string,
	x: number,
	y = 10,
	button = 0,
): MouseEvent {
	const event = new MouseEvent(type, {
		bubbles: true,
		cancelable: true,
		clientX: x,
		clientY: y,
		button,
	});
	act(() => {
		target.dispatchEvent(event);
	});
	return event;
}
