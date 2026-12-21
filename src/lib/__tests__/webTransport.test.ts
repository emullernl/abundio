import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

class FakeWebSocket {
	static readonly OPEN = 1;
	static instances: FakeWebSocket[] = [];

	readyState = 0;
	onmessage: ((event: MessageEvent) => void) | null = null;
	onopen: ((event: Event) => void) | null = null;
	onclose: ((event: CloseEvent) => void) | null = null;
	onerror: ((event: Event) => void) | null = null;
	readonly sent: string[] = [];

	constructor(readonly url: string) {
		FakeWebSocket.instances.push(this);
	}

	send(data: string): void {
		this.sent.push(data);
	}

	close(_code?: number, reason = ""): void {
		this.readyState = 3;
		this.onclose?.({ reason } as CloseEvent);
	}

	open(): void {
		this.readyState = FakeWebSocket.OPEN;
		this.onopen?.({} as Event);
	}

	receive(data: string): void {
		this.onmessage?.({ data } as MessageEvent);
	}
}

describe("web PTY transport", () => {
	let transport: typeof import("../webTransport");

	beforeEach(async () => {
		vi.resetModules();
		FakeWebSocket.instances = [];
		vi.stubGlobal("window", {
			location: { protocol: "http:", host: "localhost:8080" },
		});
		vi.stubGlobal("WebSocket", FakeWebSocket);
		transport = await import("../webTransport");
	});

	afterEach(() => {
		vi.unstubAllGlobals();
	});

	it("resyncs subscribed PTY ids and routes output only to matching listeners", async () => {
		const first = vi.fn();
		const second = vi.fn();
		const stopFirst = transport.listenPtyOutput("pty-one", first);
		const stopSecond = transport.listenPtyOutput("pty-two", second);
		const opening = transport.connectWebSocket();
		const socket = FakeWebSocket.instances[0];

		socket.open();
		await opening;
		await Promise.resolve();

		const request = socket.sent
			.map((message) => JSON.parse(message))
			.find((message) => message.command === "pty_resync");
		expect(request).toBeDefined();
		if (!request) throw new Error("PTY resync was not requested.");
		expect(request.args.ptyIds).toEqual(["pty-one", "pty-two"]);
		socket.receive(JSON.stringify({ t: "response", id: request.id, ok: null }));
		socket.receive(
			JSON.stringify({ t: "pty", ptyId: "pty-two", bytes: "AQID" }),
		);

		expect(first).not.toHaveBeenCalled();
		expect(second).toHaveBeenCalledWith(new Uint8Array([1, 2, 3]));
		stopFirst();
		stopSecond();
	});
});
