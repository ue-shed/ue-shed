import { describe, expect, it } from "vitest";
import {
	nativeRefreshTiming,
	summarizeDurations,
	validateProjectIndexBenchmarkEvidence
} from "./benchmark-project-index-result.js";

function sample(durationMs: number) {
	return {
		cacheBytes: 128,
		durationMs,
		index: {
			changedPackages: 1,
			emittedHeaders: 1,
			generation: 1,
			inputCandidates: 0,
			mapCount: 0,
			packageCount: 1,
			queryPages: 5,
			removedPackages: 0
		},
		largestProtocolFrameBytes: 64,
		nodePeakRssBytes: 1024,
		protocolBytes: 256,
		rustPeakRssBytes: null,
		timings: {
			foldingMs: 1,
			native: {
				committingMs: 1,
				comparingMs: 2,
				committedEvidenceRows: 1,
				durationMs: 5,
				enumeratingMs: 1,
				evidenceWriteMs: 1,
				headerReads: 1,
				headerProcessingExcludingEvidenceWritesMs: 0,
				removedEvidenceRows: 0,
				readingHeadersMs: 1,
				stagedEvidenceRows: 1
			},
			queryMs: 3,
			refreshMs: 6
		}
	};
}

function scenario() {
	const samples = [sample(10), sample(20)];
	return {
		distribution: summarizeDurations(samples.map((entry) => entry.durationMs)),
		failureKinds: [],
		notes: "Aggregate fixture evidence.",
		samples,
		status: "completed" as const
	};
}

function evidence() {
	return {
		schemaVersion: 4 as const,
		generatedAt: "2026-08-04T00:00:00.000Z",
		configuration: {
			mutationScenarios: "not_requested" as const,
			reader: "uasset.exe",
			readerBuild: "performed" as const,
			runs: 2,
			warmups: 1
		},
		git: { dirty: true, revision: "abcdef" },
		machine: {
			architecture: "x64",
			cpuCount: 1,
			cpuModel: "Fixture CPU",
			memoryBytes: 1024,
			nodeVersion: "v26",
			operatingSystem: "fixture",
			rustVersion: "rustc fixture"
		},
		scenarios: {
			"project_index.cold_build": scenario(),
			"project_index.warm_noop": scenario()
		}
	};
}

describe("project-index benchmark evidence", () => {
	const metrics =
		"changed=12 staged_rows=12 committed_rows=12 removed_rows=0 duration_ms=135 " +
		"enumerating_ms=3 comparing_ms=2 reading_headers_ms=100 committing_ms=30 evidence_write_ms=35";

	it("excludes only staging from header time, leaving publication in the commit phase", () => {
		expect(nativeRefreshTiming(metrics + " staging_ms=10")).toMatchObject({
			headerProcessingExcludingEvidenceWritesMs: 90,
			evidenceWriteMs: 35,
			committingMs: 30
		});
		expect(
			nativeRefreshTiming(metrics + " staging_ms=0")
				?.headerProcessingExcludingEvidenceWritesMs
		).toBe(100);
	});

	it("retains the previous estimate for baseline workers without staging timings", () => {
		expect(nativeRefreshTiming(metrics)?.headerProcessingExcludingEvidenceWritesMs).toBe(65);
	});

	it("accepts coherent aggregate evidence", () => {
		expect(validateProjectIndexBenchmarkEvidence(evidence())).toEqual(evidence());
	});

	it.each([NaN, Infinity, -Infinity])(
		"refuses a non-finite phase measurement (%s)",
		(duration) => {
			const invalid = evidence();
			const first = invalid.scenarios["project_index.cold_build"].samples[0];
			if (!first) throw new Error("The benchmark fixture has no first sample.");
			first.timings.native.enumeratingMs = duration;
			expect(() => validateProjectIndexBenchmarkEvidence(invalid)).toThrow();
		}
	);

	it("rejects unknown fields and supplied paths", () => {
		const withPath = { ...evidence(), projectRoot: "C:/Studio/SecretProject" };
		expect(() => validateProjectIndexBenchmarkEvidence(withPath)).toThrow("outside");

		const leakedInNotes = evidence();
		leakedInNotes.scenarios["project_index.cold_build"].notes =
			"Measured C:/Studio/SecretProject";
		expect(() =>
			validateProjectIndexBenchmarkEvidence(leakedInNotes, ["C:/Studio/SecretProject"])
		).toThrow("project path");
	});

	it("rejects drift between samples, summaries, and mutation configuration", () => {
		const drifted = evidence();
		drifted.scenarios["project_index.cold_build"] = {
			...drifted.scenarios["project_index.cold_build"],
			distribution: {
				...drifted.scenarios["project_index.cold_build"].distribution,
				meanMs: 999
			}
		};
		expect(() => validateProjectIndexBenchmarkEvidence(drifted)).toThrow("distribution");

		const original = evidence();
		const missingMutations = {
			...original,
			configuration: {
				...original.configuration,
				mutationScenarios: "disposable_project" as const
			}
		};
		expect(() => validateProjectIndexBenchmarkEvidence(missingMutations)).toThrow(
			"Mutation scenario"
		);
	});
});
