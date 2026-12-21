import { decodeBase64 } from "./base64";

type UnlistenFn = () => void;
type EventCallback<T = unknown> = (event: { payload: T }) => void;
type PtyCallback = (ptyId: string, bytes: Uint8Array) => void;
type Pending = {
	resolve: (value: unknown) => void;
	reject: (reason: unknown) => void;
};

let socket: WebSocket | null = null;
let connecting: Promise<WebSocket> | null = null;
let nextRequestId = 0;
let reconnectDelay = 1_000;
let reconnectTimer: ReturnType<typeof setTimeout> | null = null;

const pending = new Map<number, Pending>();
const eventListeners = new Map<string, Set<EventCallback>>();
const ptyListeners = new Map<string, Set<PtyCallback>>();

function hasSubscribers(): boolean {
	return eventListeners.size > 0 || ptyListeners.size > 0;
}

function websocketUrl(): string {
	const scheme = window.location.protocol === "https:" ? "wss:" : "ws:";
	return `${scheme}//${window.location.host}/ws`;
}

function rejectPending(reason: Error): void {
	for (const request of pending.values()) request.reject(reason);
	pending.clear();
}

function dispatch(message: unknown): void {
	if (!message || typeof message !== "object") return;
	const record = message as Record<string, unknown>;
	if (record.t === "response" && typeof record.id === "number") {
		const request = pending.get(record.id);
		if (!request) return;
		pending.delete(record.id);
		if ("err" in record) request.reject(record.err);
		else request.resolve(record.ok);
		return;
	}
	if (
		record.t === "event" &&
		typeof record.name === "string" &&
		"payload" in record
	) {
		for (const callback of [...(eventListeners.get(record.name) ?? [])]) {
			try {
				callback({ payload: record.payload });
			} catch (error) {
				console.error("[web IPC] event listener failed", error);
			}
		}
		return;
	}
	if (
		record.t === "pty" &&
		typeof record.ptyId === "string" &&
		typeof record.bytes === "string"
	) {
		const bytes = decodeBase64(record.bytes);
		for (const callback of [...(ptyListeners.get(record.ptyId) ?? [])]) {
			try {
				callback(record.ptyId, bytes);
			} catch (error) {
				console.error("[web IPC] PTY listener failed", error);
			}
		}
		return;
	}
	if (record.t === "closed") {
		const reason =
			typeof record.reason === "string"
				? record.reason
				: "The Abundio Host connection closed.";
		socket?.close(1011, reason.slice(0, 120));
	}
}

function scheduleReconnect(): void {
	if (reconnectTimer || !hasSubscribers()) return;
	const delay = reconnectDelay;
	reconnectDelay = Math.min(reconnectDelay * 2, 30_000);
	reconnectTimer = setTimeout(() => {
		reconnectTimer = null;
		void connectWebSocket().catch((error) => {
			console.error("[web IPC] reconnect failed", error);
		});
	}, delay);
}

export function connectWebSocket(): Promise<WebSocket> {
	if (socket?.readyState === WebSocket.OPEN) return Promise.resolve(socket);
	if (connecting) return connecting;
	if (reconnectTimer) {
		clearTimeout(reconnectTimer);
		reconnectTimer = null;
	}

	const next = new WebSocket(websocketUrl());
	next.onmessage = (event) => {
		if (typeof event.data !== "string") {
			next.close(1003, "Only text messages are supported.");
			return;
		}
		try {
			dispatch(JSON.parse(event.data));
		} catch (error) {
			console.error("[web IPC] invalid server message", error);
		}
	};

	let resolveOpen!: (value: WebSocket) => void;
	let rejectOpen!: (reason: unknown) => void;
	const openPromise = new Promise<WebSocket>((resolve, reject) => {
		resolveOpen = resolve;
		rejectOpen = reject;
	});
	connecting = openPromise;

	next.onopen = () => {
		socket = next;
		reconnectDelay = 1_000;
		if (connecting === openPromise) connecting = null;
		resolveOpen(next);
		if (ptyListeners.size > 0) {
			void request("pty_resync", {
				ptyIds: [...ptyListeners.keys()],
			}).catch((error) => {
				console.error("[web IPC] could not resync PTY output", error);
			});
		}
	};
	next.onclose = (event) => {
		if (socket === next) socket = null;
		if (connecting === openPromise) {
			connecting = null;
			rejectOpen(
				new Error(event.reason || "Could not connect to the Abundio Host."),
			);
		}
		rejectPending(
			new Error(
				event.reason || "The Web UI connection to the Abundio Host closed.",
			),
		);
		scheduleReconnect();
	};
	next.onerror = () => {
		// The close event carries the useful reason and settles pending calls.
	};
	return openPromise;
}

export async function request<T>(command: string, args?: unknown): Promise<T> {
	const connection = await connectWebSocket();
	if (connection.readyState !== WebSocket.OPEN) {
		throw new Error("The Web UI connection is not open.");
	}
	const id = ++nextRequestId;
	return new Promise<T>((resolve, reject) => {
		pending.set(id, { resolve: resolve as (value: unknown) => void, reject });
		try {
			connection.send(
				JSON.stringify({ t: "invoke", id, command, args: args ?? null }),
			);
		} catch (error) {
			pending.delete(id);
			reject(error);
		}
	});
}

export async function listen<T>(
	event: string,
	callback: EventCallback<T>,
): Promise<UnlistenFn> {
	let callbacks = eventListeners.get(event);
	if (!callbacks) {
		callbacks = new Set();
		eventListeners.set(event, callbacks);
	}
	callbacks.add(callback as EventCallback);
	try {
		await connectWebSocket();
	} catch (error) {
		callbacks.delete(callback as EventCallback);
		if (callbacks.size === 0) eventListeners.delete(event);
		throw error;
	}
	return () => {
		const current = eventListeners.get(event);
		if (!current) return;
		current.delete(callback as EventCallback);
		if (current.size === 0) eventListeners.delete(event);
	};
}

export function listenPtyOutput(
	ptyId: string,
	callback: (bytes: Uint8Array) => void,
): UnlistenFn {
	let callbacks = ptyListeners.get(ptyId);
	const wasSubscribed = callbacks !== undefined;
	if (!callbacks) {
		callbacks = new Set();
		ptyListeners.set(ptyId, callbacks);
	}
	const listener: PtyCallback = (_id, bytes) => callback(bytes);
	callbacks.add(listener);
	if (!wasSubscribed && socket?.readyState === WebSocket.OPEN) {
		void request("pty_resync", { ptyIds: [ptyId] }).catch((error) => {
			console.error("[web IPC] could not resync PTY output", error);
		});
	}
	return () => {
		const current = ptyListeners.get(ptyId);
		if (!current) return;
		current.delete(listener);
		if (current.size === 0) ptyListeners.delete(ptyId);
	};
}
