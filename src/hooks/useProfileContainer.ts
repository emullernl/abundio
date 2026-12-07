import { useEffect, useState } from "react";
import { profileContainersApi } from "../lib/ipc";
import type { ProfileContainerState } from "../lib/types";

/**
 * A Profile's **Run all Workspaces in one container** switch and its
 * **Profile container** (ADR-0086), kept fresh while mounted. `hostId`: a
 * Joined profile's Host. `null` until known, or when the Host cannot say.
 * A new `reload` value reads it again.
 */
export function useProfileContainer(
	profileId: string | null,
	hostId: string | null,
	reload = 0,
): ProfileContainerState | null {
	const [state, setState] = useState<ProfileContainerState | null>(null);
	// Another Profile or Host: never show the last one's state meanwhile.
	const key = `${hostId ?? ""}\u0000${profileId ?? ""}`;
	const [shownKey, setShownKey] = useState(key);
	const stale = shownKey !== key;
	if (stale) {
		setShownKey(key);
		setState(null);
	}
	// biome-ignore lint/correctness/useExhaustiveDependencies: `reload` re-reads on purpose
	useEffect(() => {
		if (!profileId) {
			setState(null);
			return;
		}
		let live = true;
		const load = () =>
			profileContainersApi
				.get(profileId, hostId)
				.then((s) => live && setState(s))
				.catch(() => live && setState(null));
		void load();
		const off = profileContainersApi.onChanged((id) => {
			if (id === profileId) void load();
		});
		return () => {
			live = false;
			void off.then((f) => f());
		};
		// `reload` only asks for a fresh read.
	}, [profileId, hostId, reload]);
	return stale ? null : state;
}
