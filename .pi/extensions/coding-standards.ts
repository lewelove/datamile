/**
 * Adds CODING_STANDARDS.md to the project instructions of every run, in the same section
 * that holds the AGENTS.md files.
 *
 * Pi finds context files by a fixed list of names, so CODING_STANDARDS.md stays out of the
 * prompt unless a file adds it. This extension looks for CODING_STANDARDS.md in the folder
 * of each loaded context file. A standards file in the same folder as an AGENTS.md joins
 * the prompt once per run, and the file is read again on each run so an edit applies to the
 * next message.
 */

import * as fs from "node:fs";
import * as path from "node:path";
import type { ExtensionAPI } from "@earendil-works/pi-coding-agent";

const STANDARDS_FILE_NAME = "CODING_STANDARDS.md";

export default function codingStandardsExtension(pi: ExtensionAPI) {
	pi.on("before_agent_start", async (event) => {
		const contextFiles = event.systemPromptOptions.contextFiles;
		const standardsPaths: string[] = [];

		// Collect first and add later. Adding while the loop runs would visit the new entry.
		for (const contextFile of contextFiles) {
			const standardsPath = path.join(path.dirname(contextFile.path), STANDARDS_FILE_NAME);
			if (fs.existsSync(standardsPath)) {
				standardsPaths.push(standardsPath);
			}
		}

		for (const standardsPath of standardsPaths) {
			contextFiles.push({
				path: standardsPath,
				content: fs.readFileSync(standardsPath, "utf8"),
			});
		}
	});
}
