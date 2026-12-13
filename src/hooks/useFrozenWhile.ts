import { useRef } from "react";

/** The live `value`, held still while `frozen`: an open menu must not add or
 *  drop a row under the pointer because something changed in the background. */
export function useFrozenWhile<T>(value: T, frozen: boolean): T {
	const held = useRef(value);
	if (!frozen) held.current = value;
	return held.current;
}
