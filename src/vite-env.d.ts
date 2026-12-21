/// <reference types="vite/client" />

interface ImportMetaEnv {
	readonly VITE_ABUNDIO_WEB?: string;
}

declare module "*.css" {
	const content: string;
	export default content;
}

declare module "@xterm/xterm/css/xterm.css";
