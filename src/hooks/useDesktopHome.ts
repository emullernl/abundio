import { useEffect, useState } from "react";
import { homeDir } from "../lib/desktop";

let cached: string | null = null;
let inflight: Promise<string | null> | null = null;

/** This computer's home folder, or `null` until it is known (or where there
 *  is none, as in tests). Read once per Window. */
export function useDesktopHome(): string | null {
	const [home, setHome] = useState(cached);
	useEffect(() => {
		if (cached !== null) return;
		inflight ??= homeDir()
			.then((h) => {
				cached = h;
				return h;
			})
			.catch(() => null);
		let live = true;
		void inflight.then((h) => {
			if (live) setHome(h);
		});
		return () => {
			live = false;
		};
	}, []);
	return home;
}
