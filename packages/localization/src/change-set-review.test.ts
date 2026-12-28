import { expect, it } from "vitest";
import { reviewLocalizationChangeSet } from "./change-set-review.js";
import type { LocalizationChange } from "./change-sets.js";
import { localizationError } from "./decode.js";
import { localizationEvidenceFingerprint, localizationReviewFingerprint } from "./review-file.js";
import {
	CultureCode,
	LocalizationTargetName,
	TextKey,
	TextNamespace,
	type LocalizationTargetEvidence,
	type POEntry
} from "./schema.js";

const target = LocalizationTargetName.make("Test");
const de = CultureCode.make("de");
const fr = CultureCode.make("fr");
const title = { namespace: TextNamespace.make("Menu"), key: TextKey.make("Title") };
const other = { ...title, namespace: TextNamespace.make("Window") };
const source = { Text: "Title" };
const provenance = { relativePath: "Test.po", contentHash: "hash", size: 1, modifiedTime: "" };
const missing = {
	status: "failed",
	relativePath: null,
	error: localizationError("file_missing")
} as const;
const poEntry = (identity: POEntry["identity"], text: string): POEntry => ({
	identity,
	msgid: source.Text,
	msgstr: { 0: text },
	translatorComments: [],
	extractedComments: [],
	referenceComments: [],
	flags: [],
	previousMsgidLines: []
});

function evidence(header = poEntry(null, "Header")): LocalizationTargetEvidence {
	const po = (entries: POEntry[]) =>
		({
			status: "read",
			provenance,
			value: { format: "Unreal", hasSourceText: true, entries }
		}) as const;
	return {
		schemaVersion: 1,
		target: {
			name: target,
			source: "config_only",
			nativeCulture: null,
			cultures: [de, fr],
			configs: [],
			outputPaths: {
				manifest: null,
				archives: {},
				portableObjects: {},
				resources: {},
				locmeta: null,
				wordCount: null,
				conflicts: null
			},
			poFormat: "Unreal",
			collapseMode: "IdenticalTextIdAndSource"
		},
		manifest: {
			status: "read",
			provenance,
			value: {
				formatVersion: 1,
				diagnostics: [],
				entries: [
					{ ...title, source, path: "" },
					{ ...title, source: { Text: "Later" }, path: "" },
					{ ...other, source, path: "" }
				]
			}
		},
		cultures: [
			{
				culture: de,
				po: po([header, poEntry(title, "A"), poEntry(title, "B"), poEntry(other, "C")]),
				archive: {
					status: "read",
					provenance,
					value: {
						formatVersion: 2,
						diagnostics: [],
						entries: [
							{ ...title, source, translation: { Text: "Archived" } },
							{ ...other, source, translation: { Text: "First" } },
							{ ...other, source, translation: { Text: "Second" } }
						]
					}
				}
			},
			{ culture: fr, po: po([poEntry(title, "Titre")]), archive: missing }
		],
		locmeta: missing,
		wordCount: missing
	};
}

const change: LocalizationChange = {
	target,
	culture: de,
	...title,
	source: source.Text,
	previousTranslation: "Archived",
	translation: "New"
};
const proposals = (...changes: LocalizationChange[]) => ({
	schemaVersion: 1 as const,
	provenance: { producer: "test", files: [] },
	changes
});

it("visits a PO entry once for a whole batch", () => {
	let visits = 0;
	const files = evidence({
		...poEntry(null, "Header"),
		get identity() {
			visits++;
			return null;
		}
	});
	const batch = proposals(
		...Array.from({ length: 100 }, (_, i) => ({
			...change,
			key: TextKey.make(String(i))
		}))
	);
	expect(reviewLocalizationChangeSet(files, batch).changes).toHaveLength(100);
	expect(visits).toBe(1);
});

it("matches single-line reviews across cultures, namespaces and duplicate evidence", () => {
	const files = evidence();
	const batch = proposals(
		{ ...change, culture: fr, previousTranslation: "Titre" },
		change,
		{ ...change, ...other, previousTranslation: "First" },
		{ ...change, previousTranslation: "A" }
	);
	const review = reviewLocalizationChangeSet(files, batch);
	expect(review.changes).toEqual(
		batch.changes.flatMap((item) => reviewLocalizationChangeSet(files, proposals(item)).changes)
	);
	expect(review.changes.map((item) => item.currentTranslation)).toEqual([
		"Titre",
		"Archived",
		"First",
		"Archived"
	]);
	expect(review.files.map((file) => [file.culture, file.changes])).toEqual([
		[de, 2],
		[fr, 1]
	]);
	expect(localizationEvidenceFingerprint(files, de, other)).toBe(
		localizationReviewFingerprint("Title", "First")
	);
});

it("distinguishes unreadable archives from missing ones in a batch", () => {
	const files = evidence();
	const unreadable = { ...missing, error: localizationError("file_unreadable") };
	const batch = proposals(change, { ...change, culture: fr, previousTranslation: null });
	const cultures = files.cultures.map((item) =>
		item.culture === fr ? { ...item, archive: unreadable } : item
	);
	expect(reviewLocalizationChangeSet({ ...files, cultures }, batch).changes[1]).toMatchObject({
		outcome: "ready",
		currentTranslation: null
	});
});

it("uses supplied lines in proposal order without loading files or requesting ineligible lines", () => {
	const files = evidence();
	const external = {
		...files,
		get manifest(): never {
			throw new Error("Host review must not read the parsed files");
		}
	};
	const batch = proposals(
		{ ...change, target: LocalizationTargetName.make("Other") },
		{ ...change, culture: CultureCode.make("it") },
		{ ...change, culture: fr },
		change
	);
	const seen: CultureCode[] = [];
	const result = reviewLocalizationChangeSet(external, batch, (item) => {
		seen.push(item.culture);
		return {
			source: item.source,
			currentTranslation: item.previousTranslation,
			po: { msgid: item.source },
			poHasSourceText: true
		};
	});
	expect(seen).toEqual([fr, de]);
	expect(result.changes.map((item) => item.outcome)).toEqual([
		"wrong_target",
		"culture_unavailable",
		"ready",
		"ready"
	]);
});
