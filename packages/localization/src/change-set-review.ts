import { Schema } from "effect";
import { LocalizationChange, type LocalizationChangeSet } from "./change-sets.js";
import {
	CultureCode,
	type LocalizationIdentity,
	LocalizationTargetName,
	type ArchiveEntry,
	type LocalizationTargetEvidence,
	type POEntry,
	type TextKey,
	type TextNamespace
} from "./schema.js";

/**
 * Why a proposed change can or cannot be written now. Only `ready` changes are written; every
 * other outcome explains what changed since the proposal or what evidence is missing.
 */
export const LocalizationChangeOutcome = Schema.Literals([
	"ready",
	"unchanged",
	"wrong_target",
	"culture_unavailable",
	"not_in_manifest",
	"stale_source",
	"not_in_po",
	"po_out_of_date",
	"stale_translation"
]);
export type LocalizationChangeOutcome = typeof LocalizationChangeOutcome.Type;

/**
 * One proposal classified against current evidence, including the effective translation
 * before writing. Only a ready outcome is eligible for replacement.
 */
export const LocalizationChangeReview = Schema.Struct({
	change: LocalizationChange,
	outcome: LocalizationChangeOutcome,
	/** What the next sync would ship before this change: a pending PO edit, else the archive. */
	currentTranslation: Schema.NullOr(Schema.String)
});
export type LocalizationChangeReview = typeof LocalizationChangeReview.Type;

/**
 * Currentness review and PO files a proposed write would replace. Hosts can check these files
 * out before applying; review itself neither writes nor reserves them against later changes.
 */
export const LocalizationChangeSetReview = Schema.Struct({
	target: LocalizationTargetName,
	changes: Schema.Array(LocalizationChangeReview),
	/** PO files a write would replace. Hosts check these out before writing. */
	files: Schema.Array(
		Schema.Struct({
			culture: CultureCode,
			relativePath: Schema.String,
			contentHash: Schema.String,
			changes: Schema.Int
		})
	)
});
export type LocalizationChangeSetReview = typeof LocalizationChangeSetReview.Type;

const same = (left: LocalizationIdentity, right: LocalizationIdentity) =>
	left.namespace === right.namespace && left.key === right.key;

/**
 * The translation the next sync ships: a non-empty PO msgstr wins over the archive (import rule).
 * Given one entry of each, this is the rule; `shippedEvidenceTranslation` applies it to a line's
 * entries as the Game Text join does.
 */
export function currentLocalizationTranslation(
	archiveTranslation: string | null,
	po: POEntry | undefined
): string | null {
	const pending = po?.msgstr["0"];
	return pending !== undefined && pending !== "" ? pending : archiveTranslation;
}

/**
 * The translation the next sync ships, decided as the Game Text join decides it so review
 * fingerprints match the engine's. A pending PO edit counts only with one PO entry, at most one
 * archive entry and a read or missing archive (`undefined`: unreadable); else the first archive
 * entry ships. Unlike the join, an `IdenticalNamespaceAndSource` PO's pending edit never counts.
 */
export function shippedEvidenceTranslation(
	archive: readonly ArchiveEntry[] | undefined,
	po: readonly POEntry[]
): string | null {
	const archived = archive?.[0]?.translation.Text ?? null;
	const pending =
		archive !== undefined && archive.length <= 1 && po.length === 1 ? po[0] : undefined;
	return currentLocalizationTranslation(archived, pending);
}

type CultureEvidence = LocalizationTargetEvidence["cultures"][number];

function archiveEntries(archive: CultureEvidence["archive"]): readonly ArchiveEntry[] | undefined {
	if (archive.status === "read") return archive.value.entries;
	return archive.error.code === "file_missing" ? [] : undefined;
}

/** A culture's archive entries for a line: undefined when the archive exists but is unreadable. */
export function evidenceArchiveEntries(
	archive: CultureEvidence["archive"],
	identity: LocalizationIdentity
): readonly ArchiveEntry[] | undefined {
	return archiveEntries(archive)?.filter((entry) => same(entry, identity));
}

/**
 * What review reads of one change's line, when a host has already read it, such as from a Game
 * Text index: with it, review decodes no whole localization file.
 */
export interface LocalizationChangeLine {
	/** The manifest's source; undefined when the manifest has no entry with the identity. */
	readonly source: string | undefined;
	/** What the next sync ships before the change. */
	readonly currentTranslation: string | null;
	/** The PO entry with the identity; undefined when the PO has none. */
	readonly po: { readonly msgid: string } | undefined;
	/** Whether the PO carries source text, so an entry exported before the source changed shows. */
	readonly poHasSourceText: boolean;
}

/** Single-line lookups and review fingerprints can scan directly without a batch index. */
export function localizationEvidenceLine(
	manifest: LocalizationTargetEvidence["manifest"],
	culture: CultureEvidence,
	identity: LocalizationIdentity
): LocalizationChangeLine {
	const source =
		manifest.status === "read"
			? manifest.value.entries.find((entry) => same(entry, identity))?.source.Text
			: undefined;
	if (source === undefined)
		return { source, currentTranslation: null, po: undefined, poHasSourceText: false };
	const document = culture.po.status === "read" ? culture.po.value : undefined;
	const entries =
		document?.entries.filter(
			(entry) => entry.identity !== null && same(entry.identity, identity)
		) ?? [];
	return {
		source,
		currentTranslation: shippedEvidenceTranslation(
			evidenceArchiveEntries(culture.archive, identity),
			entries
		),
		po: entries[0],
		poHasSourceText: document?.hasSourceText ?? false
	};
}

/** Scan the file once, retaining only requested identities and their duplicates in file order. */
function matchingEntries<A>(
	requested: readonly LocalizationIdentity[],
	entries: readonly A[],
	identityOf: (entry: A) => LocalizationIdentity | null
) {
	const namespaces = new Map<TextNamespace, Map<TextKey, A[]>>();
	for (const { namespace, key } of requested) {
		const keys = namespaces.get(namespace) ?? new Map<TextKey, A[]>();
		keys.set(key, []);
		namespaces.set(namespace, keys);
	}
	const find = ({ namespace, key }: LocalizationIdentity) => namespaces.get(namespace)?.get(key);
	for (const entry of entries) {
		const identity = identityOf(entry);
		if (identity !== null) find(identity)?.push(entry);
	}
	return (identity: LocalizationIdentity): readonly A[] => find(identity) ?? [];
}

/** A host can supply lines directly. Otherwise read just the files involved in this batch. */
function reviewLines(
	evidence: LocalizationTargetEvidence,
	changes: readonly LocalizationChange[],
	supplied: ((change: LocalizationChange) => LocalizationChangeLine) | undefined
): (change: LocalizationChange) => LocalizationChangeLine | undefined {
	const cultures = new Map<
		CultureCode,
		{ files: CultureEvidence; requested: LocalizationChange[] }
	>();
	for (const item of evidence.cultures) {
		if (!cultures.has(item.culture)) cultures.set(item.culture, { files: item, requested: [] });
	}
	if (supplied || changes.length === 1) {
		return (change) => {
			const culture = cultures.get(change.culture)?.files;
			if (culture?.po.status !== "read") return undefined;
			return (
				supplied?.(change) ?? localizationEvidenceLine(evidence.manifest, culture, change)
			);
		};
	}
	for (const change of changes) {
		if (change.target === evidence.target.name)
			cultures.get(change.culture)?.requested.push(change);
	}

	const batches = [...cultures.values()].flatMap(({ files, requested }) =>
		requested.length > 0 && files.po.status === "read"
			? [{ requested, document: files.po.value, archive: archiveEntries(files.archive) }]
			: []
	);
	if (batches.length === 0) return () => undefined;
	const manifest = evidence.manifest.status === "read" ? evidence.manifest.value.entries : [];
	const sources = matchingEntries(
		batches.flatMap((batch) => batch.requested),
		manifest,
		(entry) => entry
	);
	const result = new Map<LocalizationChange, LocalizationChangeLine>();
	for (const { document, archive, requested } of batches) {
		const po = matchingEntries(requested, document.entries, (entry) => entry.identity);
		const translations = archive && matchingEntries(requested, archive, (entry) => entry);
		for (const change of requested) {
			const entries = po(change);
			result.set(change, {
				source: sources(change)[0]?.source.Text,
				currentTranslation: shippedEvidenceTranslation(translations?.(change), entries),
				po: entries[0],
				poHasSourceText: document.hasSourceText
			});
		}
	}
	return (change) => result.get(change);
}

/**
 * Revalidates every change against fresh evidence. Pure: it neither reads nor writes files. With
 * `lines`, each change's line comes from the host instead of the evidence's parsed files; the
 * evidence then gives only the target, its cultures and their files' statuses and provenance.
 */
export function reviewLocalizationChangeSet(
	evidence: LocalizationTargetEvidence,
	changeSet: LocalizationChangeSet,
	lines?: (change: LocalizationChange) => LocalizationChangeLine
): LocalizationChangeSetReview {
	const target = evidence.target.name;
	const readLine = reviewLines(evidence, changeSet.changes, lines);
	const readyByCulture = new Map<CultureCode, number>();
	const changes = changeSet.changes.map((change): LocalizationChangeReview => {
		const review = (
			outcome: LocalizationChangeOutcome,
			currentTranslation: string | null = null
		) => LocalizationChangeReview.make({ change, outcome, currentTranslation });
		if (change.target !== target) return review("wrong_target");
		const line = readLine(change);
		if (line === undefined) return review("culture_unavailable");
		const { source, po, currentTranslation: current } = line;
		if (source === undefined) return review("not_in_manifest");
		if (source !== change.source) return review("stale_source");
		if (po === undefined) return review("not_in_po", current);
		// A PO exported before the source changed would import the edit against the old source.
		if (line.poHasSourceText && po.msgid !== source) return review("po_out_of_date", current);
		// Absent and empty both mean nothing ships. A gather gives a new key an empty translation,
		// so an edit staged before the gather, against no translation at all, is still current.
		if ((change.previousTranslation ?? "") !== (current ?? ""))
			return review("stale_translation", current);
		if (change.translation === current) return review("unchanged", current);
		readyByCulture.set(change.culture, (readyByCulture.get(change.culture) ?? 0) + 1);
		return review("ready", current);
	});
	const files = evidence.cultures.flatMap((culture) => {
		const ready = readyByCulture.get(culture.culture) ?? 0;
		return ready > 0 && culture.po.status === "read"
			? [
					{
						culture: culture.culture,
						relativePath: culture.po.provenance.relativePath,
						contentHash: culture.po.provenance.contentHash,
						changes: ready
					}
				]
			: [];
	});
	return LocalizationChangeSetReview.make({ target, changes, files });
}

/** True when nothing blocks writing: every change is ready or already in place. */
export function localizationChangeSetIsCurrent(review: LocalizationChangeSetReview): boolean {
	return review.changes.every((item) => item.outcome === "ready" || item.outcome === "unchanged");
}
