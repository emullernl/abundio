import { useEffect } from "react";
import {
	listen,
	SYSTEM_REDUCE_TRANSPARENCY_CHANGED,
	systemAppearance,
} from "../lib/ipc";
import { isWindows } from "../lib/platform";
import { useSettingsStore } from "../stores/settingsStore";

/**
 * Keep this Window's copy of the computer's **Reduce transparency** option
 * current (ADR-0087): asked on mount, again whenever the Window gains focus on
 * Windows (which has no change event), and taken from Rust's change event on
 * macOS. Linux has no option, so one answer is enough.
 * Every root (Profile, Settings and File windows) calls it once.
 */
export function useSystemReduceTransparency(): void {
	useEffect(() => {
		let cancelled = false;
		const set = (reduce: boolean) => {
			if (cancelled || typeof reduce !== "boolean") return;
			if (useSettingsStore.getState().systemReduceTransparency === reduce)
				return;
			useSettingsStore.getState().setSystemReduceTransparency(reduce);
		};
		const ask = () => {
			systemAppearance
				.reduceTransparency()
				.then(set)
				.catch((err) =>
					console.warn("[reduceTransparency] system read failed", err),
				);
		};
		ask();
		if (isWindows) window.addEventListener("focus", ask);
		const unlisten = listen<boolean>(SYSTEM_REDUCE_TRANSPARENCY_CHANGED, (e) =>
			set(e.payload),
		);
		return () => {
			cancelled = true;
			if (isWindows) window.removeEventListener("focus", ask);
			unlisten.then((fn) => fn()).catch(() => {});
		};
	}, []);
}
