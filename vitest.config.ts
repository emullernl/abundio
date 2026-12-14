import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

// Setting up jsdom (a simulated browser page) took about 80% of a full run, so
// only the tests that need one get it: every `.test.tsx`, and any `.test.ts`
// that starts with `// @vitest-environment jsdom`. The rest run in plain Node.
export default defineConfig({
	plugins: [react()],
	test: {
		globals: true,
		setupFiles: ["./src/setupTests.ts"],
		projects: [
			{
				extends: true,
				test: {
					name: "node",
					environment: "node",
					include: ["**/*.test.{ts,mjs}"],
				},
			},
			{
				extends: true,
				test: {
					name: "dom",
					environment: "jsdom",
					include: ["**/*.test.tsx"],
				},
			},
		],
	},
});
