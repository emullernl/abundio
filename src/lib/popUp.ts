import { currentNotificationTitle } from "../stores/profileStore";
import { sendNotification } from "./desktop";

/** A desktop notification of this Window. `extra` says what a click does
 *  (`notificationRouter.ts`). */
export function popUp(body: string, extra: Record<string, string>): void {
	try {
		sendNotification({ title: currentNotificationTitle(), body, extra });
	} catch {
		// Notifications may not be permitted
	}
}
