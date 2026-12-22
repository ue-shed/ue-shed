import { AuthoringValue } from "@ue-shed/protocol";
import { CustodianExecutionMode, CustodianTargetId } from "@ue-shed/project-custodian";
import {
	GitCommit,
	PluginVariantIdentity,
	PluginVariantRequest,
	ReleaseVersion
} from "@ue-shed/plugin-distribution";
import { Schema } from "effect";
import { LocalizationGateCheck } from "@ue-shed/game-text/checks";
import {
	BuiltInCheckId,
	LocalizationReviewLens,
	LocalizationState,
	MAX_TEXT_QUERY_PAGE_SIZE,
	TextGroupBy,
	TextOriginKind
} from "@ue-shed/game-text/schema";
import { LocalizationOperation, LocalizationReviewFlag } from "@ue-shed/localization/browser";

/**
 * Where text comes from (`--kind`, repeatable; `--path`; a `--files` list file), filter clauses
 * (`--filter`, repeatable, parsed by the workflow) and the culture scope (`--cultures de,fr`).
 */
const TextWhereFields = {
	kinds: Schema.optionalKey(Schema.Array(TextOriginKind)),
	pathPrefix: Schema.optionalKey(Schema.String),
	changedFiles: Schema.optionalKey(Schema.String),
	filter: Schema.optionalKey(Schema.Array(Schema.String)),
	cultures: Schema.optionalKey(Schema.String),
	group: Schema.optionalKey(TextGroupBy)
};

const Project = { projectRoot: Schema.String };
const Reader = { reader: Schema.optionalKey(Schema.String) };
const ProjectIndexTarget = {
	cacheRoot: Schema.String,
	projectRoot: Schema.String,
	...Reader
};
/** Optional co-activation sources: a host document, and project defaults read for a platform. */
const InputCoActivationFields = {
	coActivation: Schema.optionalKey(Schema.String),
	platform: Schema.optionalKey(Schema.NonEmptyString),
	engineRoot: Schema.optionalKey(Schema.String)
};
const SessionProject = { projectRoot: Schema.String, sessionId: Schema.String };
const PositiveInt = Schema.Int.check(Schema.isGreaterThan(0));
/**
 * Which change a localization check reads: files listed in a file (`--files`) as they are on
 * disk, a submitted changelist (`--change`), a shelved one (`--shelved`), or the submitted
 * changelists after `--from` up to `--to`. The workflow takes exactly one.
 */
const ChangeSelection = {
	changedFiles: Schema.optionalKey(Schema.String),
	change: Schema.optionalKey(PositiveInt),
	shelved: Schema.optionalKey(PositiveInt),
	from: Schema.optionalKey(PositiveInt),
	to: Schema.optionalKey(PositiveInt)
};
import { ChangeOutputFormat } from "./commands/options.js";
export { ChangeOutputFormat };
const EditorPlayAction = Schema.Literals([
	"status",
	"start",
	"simulate",
	"pause",
	"resume",
	"stop"
]);

export const CliCommand = Schema.TaggedUnion({
	SavedReview: {
		domain: Schema.Literals(["blueprint", "level_sequence"]),
		path: Schema.String,
		baseline: Schema.optionalKey(Schema.String),
		...Reader
	},
	Version: {},
	LocalizationTargets: { ...Project },
	LocalizationRun: {
		...Project,
		target: Schema.String,
		operation: LocalizationOperation,
		engineRoot: Schema.optionalKey(Schema.String),
		carry: Schema.optionalKey(Schema.String),
		plan: Schema.Boolean,
		json: Schema.Boolean,
		timeout: Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 86_400 }))
	},
	LocalizationApply: {
		...Project,
		changes: Schema.String,
		skipStale: Schema.Boolean,
		review: Schema.Boolean,
		sync: Schema.Boolean,
		engineRoot: Schema.optionalKey(Schema.String),
		json: Schema.Boolean,
		timeout: Schema.Int.check(Schema.isBetween({ minimum: 1, maximum: 86_400 }))
	},
	LocalizationReview: {
		...Project,
		target: Schema.String,
		action: Schema.Literals(["set", "clear", "accept", "unaccept"]),
		culture: Schema.String,
		lines: Schema.Array(Schema.String),
		flags: Schema.Array(LocalizationReviewFlag),
		check: Schema.optionalKey(Schema.String),
		by: Schema.String,
		reviewFile: Schema.optionalKey(Schema.String)
	},
	LocalizationReport: {
		...Project,
		...Reader,
		target: Schema.String,
		baseline: Schema.optionalKey(Schema.String),
		saveBaseline: Schema.optionalKey(Schema.String)
	},
	LocalizationCheck: {
		...Project,
		...Reader,
		target: Schema.String,
		culture: Schema.optionalKey(Schema.String),
		checks: Schema.Array(BuiltInCheckId),
		changes: Schema.optionalKey(Schema.String),
		/** A rules file in place of the project's own. */
		rules: Schema.optionalKey(Schema.String)
	},
	LocalizationExport: {
		...Project,
		...Reader,
		target: Schema.String,
		culture: Schema.optionalKey(Schema.String),
		state: Schema.optionalKey(LocalizationState),
		review: Schema.optionalKey(LocalizationReviewLens),
		keyChanged: Schema.optionalKey(Schema.Boolean),
		...TextWhereFields,
		output: Schema.String
	},
	LocalizationGate: {
		...Project,
		...Reader,
		...ChangeSelection,
		targets: Schema.Array(Schema.String),
		failOn: Schema.Array(LocalizationGateCheck),
		warnOn: Schema.Array(LocalizationGateCheck),
		format: ChangeOutputFormat
	},
	LocalizationDiff: {
		...Project,
		...Reader,
		...ChangeSelection,
		targets: Schema.Array(Schema.String),
		format: ChangeOutputFormat,
		limit: PositiveInt.check(Schema.isLessThanOrEqualTo(1000))
	},
	LocalizationStatus: {
		...Project,
		...Reader,
		target: Schema.String,
		culture: Schema.optionalKey(Schema.String),
		state: Schema.optionalKey(LocalizationState),
		review: Schema.optionalKey(LocalizationReviewLens),
		keyChanged: Schema.optionalKey(Schema.Boolean),
		...TextWhereFields,
		limit: PositiveInt.check(Schema.isLessThanOrEqualTo(MAX_TEXT_QUERY_PAGE_SIZE))
	},
	InvestigationRun: {
		...Project,
		preset: Schema.String,
		format: Schema.Literals(["json", "csv"]),
		output: Schema.optionalKey(Schema.String),
		...Reader
	},
	Doctor: {},
	CustodianReport: { root: Schema.String },
	CustodianPlan: { root: Schema.String, ignorePressure: Schema.Boolean },
	CustodianPrepare: {
		root: Schema.String,
		ignorePressure: Schema.Boolean,
		mode: CustodianExecutionMode,
		outputDirectory: Schema.String,
		targetIds: Schema.Array(CustodianTargetId).check(Schema.isMinLength(1))
	},
	CustodianApply: { proposalPath: Schema.String, approvalPhrase: Schema.String },
	ConfigExplain: {
		project: Schema.String,
		section: Schema.String,
		key: Schema.String,
		platform: Schema.String,
		engineRoot: Schema.optionalKey(Schema.String),
		family: Schema.optionalKey(Schema.String)
	},
	ConfigCompare: {
		project: Schema.String,
		section: Schema.String,
		key: Schema.String,
		leftPlatform: Schema.String,
		rightPlatform: Schema.String,
		engineRoot: Schema.optionalKey(Schema.String),
		family: Schema.optionalKey(Schema.String)
	},
	EditorPlaySession: {
		action: EditorPlayAction,
		endpoint: Schema.String
	},
	EditorProjectLaunch: {
		engineRoot: Schema.optionalKey(Schema.String),
		projectDescriptor: Schema.String
	},
	EditorWorldOpen: {
		endpoint: Schema.String,
		mapPath: Schema.String,
		operationId: Schema.optionalKey(Schema.String)
	},
	ScenarioRun: {
		document: Schema.optionalKey(Schema.String),
		endpoint: Schema.String,
		evidenceLimit: Schema.optionalKey(PositiveInt)
	},
	AuditTextures: { ...Project, ruleFile: Schema.String, ...Reader },
	AuditCookedTextures: { ...Project, policyFile: Schema.String, ...Reader },
	AuditSprites: { ...Project, noSpriteResize: Schema.Boolean, ...Reader },
	AuditTextureLog: { logFile: Schema.String, top: PositiveInt },
	AuthoringTables: { ...Project, ...Reader },
	AuthoringRelationships: { ...Project, ...Reader },
	AuthoringJoin: {
		...Project,
		referenceFieldName: Schema.String,
		sourceTableObjectPath: Schema.String,
		...Reader
	},
	AuthoringAnalyze: {
		...Project,
		tableObjectPath: Schema.String,
		...Reader
	},
	AuthoringCatalog: { ...Project, endpoint: Schema.optionalKey(Schema.String), ...Reader },
	AuthoringParity: { ...Project, endpoint: Schema.String, ...Reader },
	AuthoringInspect: { assetPath: Schema.String, ...Reader },
	AuthoringLiveTables: { endpoint: Schema.String },
	AuthoringLiveInspect: { endpoint: Schema.String, tablePath: Schema.String },
	SessionsList: { ...Project },
	SessionsCreate: {
		...Project,
		assetPath: Schema.String,
		id: Schema.optionalKey(Schema.String),
		...Reader
	},
	SessionsShow: { ...SessionProject },
	SessionsResume: { ...SessionProject },
	SessionsClose: { ...SessionProject },
	SessionsDiscard: { ...SessionProject },
	SessionsUndo: { ...SessionProject },
	SessionsRedo: { ...SessionProject },
	SessionsSetCell: {
		...SessionProject,
		fieldName: Schema.String,
		rowId: Schema.String,
		tablePath: Schema.String,
		value: AuthoringValue
	},
	SessionsAddRow: {
		...SessionProject,
		atIndex: Schema.optionalKey(Schema.Int.check(Schema.isGreaterThanOrEqualTo(0))),
		rowName: Schema.String,
		tablePath: Schema.String
	},
	SessionsDuplicateRow: {
		...SessionProject,
		atIndex: Schema.optionalKey(Schema.Int.check(Schema.isGreaterThanOrEqualTo(0))),
		rowName: Schema.String,
		sourceRowId: Schema.String,
		tablePath: Schema.String
	},
	SessionsRemoveRow: { ...SessionProject, rowId: Schema.String, tablePath: Schema.String },
	SessionsRenameRow: {
		...SessionProject,
		rowId: Schema.String,
		rowName: Schema.String,
		tablePath: Schema.String
	},
	SessionsReorderRows: {
		...SessionProject,
		rowIds: Schema.Array(Schema.String),
		tablePath: Schema.String
	},
	SessionsApply: { ...SessionProject, endpoint: Schema.String },
	SessionsReconcile: { ...SessionProject, endpoint: Schema.String },
	SessionsSave: { ...SessionProject, endpoint: Schema.String },
	SessionsReview: { ...SessionProject },
	SessionsValidate: { ...SessionProject },
	SessionsDiff: { ...SessionProject },
	AssetsScan: {
		classPrefixes: Schema.optionalKey(Schema.Array(Schema.String)),
		classes: Schema.optionalKey(Schema.Array(Schema.String)),
		full: Schema.optionalKey(Schema.Boolean),
		maximumAssets: Schema.optionalKey(Schema.Int.check(Schema.isGreaterThanOrEqualTo(1))),
		names: Schema.optionalKey(Schema.Array(Schema.String)),
		path: Schema.String,
		...Reader
	},
	AssetsInfo: {
		path: Schema.String,
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	AssetsNames: {
		path: Schema.String,
		pattern: Schema.optionalKey(Schema.String),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	AssetsExp: {
		path: Schema.String,
		classPattern: Schema.optionalKey(Schema.String),
		namePattern: Schema.optionalKey(Schema.String),
		outerPattern: Schema.optionalKey(Schema.String),
		outerClassPattern: Schema.optionalKey(Schema.String),
		rootOnly: Schema.optionalKey(Schema.Boolean),
		fields: Schema.optionalKey(Schema.Array(Schema.String)),
		childFields: Schema.optionalKey(Schema.Array(Schema.String)),
		where: Schema.optionalKey(Schema.Array(Schema.String)),
		box: Schema.optionalKey(Schema.String),
		format: Schema.optionalKey(Schema.Literals(["text", "flat", "json"])),
		...Reader
	},
	AssetsDt: {
		path: Schema.String,
		rowsPattern: Schema.optionalKey(Schema.String),
		fields: Schema.optionalKey(Schema.Array(Schema.String)),
		where: Schema.optionalKey(Schema.Array(Schema.String)),
		format: Schema.optionalKey(Schema.Literals(["text", "table", "flat", "json"])),
		...Reader
	},
	AssetsQuery: {
		paths: Schema.Array(Schema.String).check(Schema.isMinLength(1)),
		extensions: Schema.optionalKey(Schema.Array(Schema.String)),
		classPattern: Schema.optionalKey(Schema.String),
		namePattern: Schema.optionalKey(Schema.String),
		outerPattern: Schema.optionalKey(Schema.String),
		outerClassPattern: Schema.optionalKey(Schema.String),
		rowsPattern: Schema.optionalKey(Schema.String),
		rootOnly: Schema.optionalKey(Schema.Boolean),
		includeAllProperties: Schema.optionalKey(Schema.Boolean),
		fields: Schema.optionalKey(Schema.Array(Schema.String)),
		childFields: Schema.optionalKey(Schema.Array(Schema.String)),
		where: Schema.optionalKey(Schema.Array(Schema.String)),
		box: Schema.optionalKey(Schema.String),
		concurrency: Schema.optionalKey(PositiveInt),
		quiet: Schema.optionalKey(Schema.Boolean),
		format: Schema.optionalKey(Schema.Literals(["text", "tsv", "flat", "json"])),
		...Reader
	},
	AssetsDiff: {
		leftPath: Schema.String,
		rightPath: Schema.String,
		classPattern: Schema.optionalKey(Schema.String),
		rowsPattern: Schema.optionalKey(Schema.String),
		filterPattern: Schema.optionalKey(Schema.String),
		noImports: Schema.optionalKey(Schema.Boolean),
		noExports: Schema.optionalKey(Schema.Boolean),
		noNames: Schema.optionalKey(Schema.Boolean),
		noFlags: Schema.optionalKey(Schema.Boolean),
		propertiesOnly: Schema.optionalKey(Schema.Boolean),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	AssetsEffective: {
		path: Schema.String,
		fields: Schema.Array(Schema.String).check(Schema.isMinLength(1)),
		classPattern: Schema.optionalKey(Schema.String),
		namePattern: Schema.optionalKey(Schema.String),
		outerPattern: Schema.optionalKey(Schema.String),
		outerClassPattern: Schema.optionalKey(Schema.String),
		projectRoot: Schema.optionalKey(Schema.String),
		engineRoot: Schema.optionalKey(Schema.String),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	AssetsCollision: {
		path: Schema.String,
		engineRoot: Schema.String,
		projectRoot: Schema.optionalKey(Schema.String),
		platform: Schema.optionalKey(Schema.String),
		classPattern: Schema.optionalKey(Schema.String),
		namePattern: Schema.optionalKey(Schema.String),
		nativeProfiles: Schema.optionalKey(Schema.Array(Schema.String)),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	AssetsVolumes: {
		paths: Schema.Array(Schema.String).check(Schema.isMinLength(1)),
		classPattern: Schema.optionalKey(Schema.String),
		namePattern: Schema.optionalKey(Schema.String),
		kindPattern: Schema.optionalKey(Schema.String),
		box: Schema.optionalKey(Schema.String),
		at: Schema.optionalKey(Schema.String),
		nativeVolumeClasses: Schema.optionalKey(Schema.Array(Schema.String)),
		nativeAttachRoot: Schema.optionalKey(Schema.Boolean),
		projectRoot: Schema.optionalKey(Schema.String),
		engineRoot: Schema.optionalKey(Schema.String),
		concurrency: Schema.optionalKey(PositiveInt),
		quiet: Schema.optionalKey(Schema.Boolean),
		format: Schema.optionalKey(Schema.Literals(["text", "tsv", "json"])),
		...Reader
	},
	TextScan: { ...Project, ...Reader },
	TextSearch: {
		...Project,
		query: Schema.String,
		...Reader,
		target: Schema.optionalKey(Schema.String),
		culture: Schema.optionalKey(Schema.String),
		state: Schema.optionalKey(LocalizationState),
		searchTranslations: Schema.optionalKey(Schema.Boolean),
		...TextWhereFields,
		limit: Schema.optionalKey(
			PositiveInt.check(Schema.isLessThanOrEqualTo(MAX_TEXT_QUERY_PAGE_SIZE))
		)
	},
	TextReview: { ...Project, ruleFile: Schema.String, ...Reader },
	TextRulesInit: { ...Project, output: Schema.optionalKey(Schema.String) },
	InputInspect: { path: Schema.String, ...Reader },
	InputAtlas: { ...Project, ...Reader },
	InputConflicts: { ...Project, ...Reader, ...InputCoActivationFields },
	InputUnused: {
		...Project,
		...Reader,
		blueprints: Schema.Boolean,
		maximumBlueprints: PositiveInt
	},
	InputPlatforms: {
		...Project,
		...Reader,
		platforms: Schema.Array(Schema.NonEmptyString),
		engineRoot: Schema.optionalKey(Schema.String),
		deviceSets: Schema.optionalKey(Schema.String)
	},
	InputExport: {
		...Project,
		...Reader,
		...InputCoActivationFields,
		format: Schema.Literals(["csv", "markdown", "json"]),
		output: Schema.optionalKey(Schema.String)
	},
	CodeText: {
		...Project,
		...Reader,
		targets: Schema.Array(Schema.NonEmptyString),
		engineRoot: Schema.optionalKey(Schema.String),
		engineVersion: Schema.optionalKey(Schema.String),
		cacheRoot: Schema.optionalKey(Schema.String),
		refreshEngineWrappers: Schema.Boolean
	},
	ProjectIndexStatus: ProjectIndexTarget,
	ProjectIndexRefresh: ProjectIndexTarget,
	ProjectIndexRebuild: ProjectIndexTarget,
	ProjectIndexCount: {
		...ProjectIndexTarget,
		exactClasses: Schema.Array(Schema.NonEmptyString),
		classPrefixes: Schema.Array(Schema.NonEmptyString),
		classNameSuffixes: Schema.Array(Schema.NonEmptyString),
		serializedNames: Schema.Array(Schema.NonEmptyString)
	},
	ProjectIndexMaps: {
		...ProjectIndexTarget,
		cursor: Schema.optionalKey(Schema.String),
		limit: PositiveInt
	},
	ProjectIndexQuery: {
		...ProjectIndexTarget,
		cursor: Schema.optionalKey(Schema.String),
		kind: Schema.Literals([
			"exact-class",
			"class-prefix",
			"class-name-suffix",
			"serialized-name"
		]),
		limit: PositiveInt,
		values: Schema.Array(Schema.String).check(Schema.isMinLength(1))
	},
	ProjectIndexDeps: {
		...Project,
		target: Schema.String,
		cacheRoot: Schema.optionalKey(Schema.String),
		cached: Schema.optionalKey(Schema.Boolean),
		plugins: Schema.optionalKey(Schema.Boolean),
		hard: Schema.optionalKey(Schema.Boolean),
		soft: Schema.optionalKey(Schema.Boolean),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	ProjectIndexRefs: {
		...Project,
		targets: Schema.Array(Schema.String).check(Schema.isMinLength(1)),
		cacheRoot: Schema.optionalKey(Schema.String),
		cached: Schema.optionalKey(Schema.Boolean),
		plugins: Schema.optionalKey(Schema.Boolean),
		transitive: Schema.optionalKey(Schema.Boolean),
		hard: Schema.optionalKey(Schema.Boolean),
		soft: Schema.optionalKey(Schema.Boolean),
		classes: Schema.optionalKey(Schema.Array(Schema.String)),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	ProjectIndexClosure: {
		...Project,
		roots: Schema.Array(Schema.String).check(Schema.isMinLength(1)),
		cacheRoot: Schema.optionalKey(Schema.String),
		cached: Schema.optionalKey(Schema.Boolean),
		plugins: Schema.optionalKey(Schema.Boolean),
		soft: Schema.optionalKey(Schema.Boolean),
		minus: Schema.optionalKey(Schema.Array(Schema.String)),
		within: Schema.optionalKey(Schema.String),
		sizes: Schema.optionalKey(Schema.Boolean),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	ProjectIndexWhy: {
		...Project,
		from: Schema.String,
		to: Schema.String,
		cacheRoot: Schema.optionalKey(Schema.String),
		cached: Schema.optionalKey(Schema.Boolean),
		plugins: Schema.optionalKey(Schema.Boolean),
		soft: Schema.optionalKey(Schema.Boolean),
		all: Schema.optionalKey(Schema.Boolean),
		slack: Schema.optionalKey(Schema.Int.check(Schema.isGreaterThanOrEqualTo(0))),
		maxPaths: Schema.optionalKey(PositiveInt),
		noVia: Schema.optionalKey(Schema.Boolean),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	ProjectIndexNamegrep: {
		...Project,
		pattern: Schema.String,
		cacheRoot: Schema.optionalKey(Schema.String),
		cached: Schema.optionalKey(Schema.Boolean),
		plugins: Schema.optionalKey(Schema.Boolean),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	ProjectIndexCook: {
		...Project,
		cacheRoot: Schema.optionalKey(Schema.String),
		cached: Schema.optionalKey(Schema.Boolean),
		plugins: Schema.optionalKey(Schema.Boolean),
		noSizes: Schema.optionalKey(Schema.Boolean),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	ProjectIndexSubclasses: {
		...Project,
		baseClass: Schema.String,
		sourceDirs: Schema.optionalKey(Schema.Array(Schema.String)),
		cacheRoot: Schema.optionalKey(Schema.String),
		cached: Schema.optionalKey(Schema.Boolean),
		plugins: Schema.optionalKey(Schema.Boolean),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	ProjectIndexExport: {
		...Project,
		outputPath: Schema.String,
		cacheRoot: Schema.optionalKey(Schema.String),
		plugins: Schema.optionalKey(Schema.Boolean),
		compact: Schema.optionalKey(Schema.Boolean),
		compactLevel: Schema.optionalKey(PositiveInt),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	ProjectIndexSeed: {
		...Project,
		snapshotPath: Schema.String,
		cacheRoot: Schema.optionalKey(Schema.String),
		plugins: Schema.optionalKey(Schema.Boolean),
		force: Schema.optionalKey(Schema.Boolean),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	ProjectIndexImport: {
		...Project,
		snapshotPath: Schema.String,
		changedPathsFile: Schema.String,
		cacheRoot: Schema.optionalKey(Schema.String),
		plugins: Schema.optionalKey(Schema.Boolean),
		onlyReadOnly: Schema.optionalKey(Schema.Boolean),
		force: Schema.optionalKey(Schema.Boolean),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	ProjectIndexWarm: {
		...Project,
		cacheRoot: Schema.optionalKey(Schema.String),
		plugins: Schema.optionalKey(Schema.Boolean),
		concurrency: Schema.optionalKey(PositiveInt),
		filter: Schema.optionalKey(Schema.String),
		limit: Schema.optionalKey(PositiveInt),
		format: Schema.optionalKey(Schema.Literals(["text", "json"])),
		...Reader
	},
	MapHistory: {
		actorClass: Schema.optionalKey(Schema.String),
		actorGuid: Schema.optionalKey(Schema.String),
		actorPackage: Schema.optionalKey(Schema.String),
		actorPath: Schema.optionalKey(Schema.String),
		concurrency: Schema.optionalKey(PositiveInt),
		mapPath: Schema.String,
		maxChangelists: Schema.optionalKey(PositiveInt),
		maxDurationMs: Schema.optionalKey(PositiveInt),
		maxMaterializedFiles: Schema.optionalKey(PositiveInt),
		maxPackages: Schema.optionalKey(PositiveInt),
		mode: Schema.optionalKey(Schema.Literals(["deep", "fast"])),
		projectRoot: Schema.String,
		since: Schema.String,
		until: Schema.optionalKey(Schema.String)
	},
	ReviewSetValidate: { reviewSetPath: Schema.String },
	ReviewPoliciesList: { reviewSetPath: Schema.String },
	ReviewPoliciesReplace: {
		overridesPath: Schema.optionalKey(Schema.String),
		policyPath: Schema.String,
		reviewSetPath: Schema.String,
		viewId: Schema.String
	},
	ReviewPoliciesApply: {
		policyId: Schema.String,
		reviewSetPath: Schema.String,
		viewIds: Schema.Array(Schema.String).check(Schema.isMinLength(1))
	},
	ReviewViewPut: { reviewSetPath: Schema.String, viewPath: Schema.String },
	ReviewFramingCandidates: {
		endpoint: Schema.String,
		parametersPath: Schema.optionalKey(Schema.String)
	},
	ReviewFramingApprove: {
		candidateId: Schema.String,
		endpoint: Schema.String,
		parametersPath: Schema.optionalKey(Schema.String),
		reviewSetPath: Schema.String,
		viewId: Schema.String
	},
	ReviewAuthoringStart: {
		endpoint: Schema.String,
		projectRoot: Schema.String,
		reviewSetPath: Schema.String,
		viewId: Schema.String
	},
	ReviewAuthoringBootstrap: { endpoint: Schema.String, ...Project },
	ReviewAuthoringAppend: {
		endpoint: Schema.String,
		projectRoot: Schema.String,
		reviewSetPath: Schema.String
	},
	ReviewAuthoringShow: { ...SessionProject },
	ReviewAuthoringTune: { ...SessionProject, patchPath: Schema.String },
	ReviewAuthoringResume: { ...SessionProject, endpoint: Schema.String },
	ReviewAuthoringDiscard: { ...SessionProject },
	ReviewAuthoringReframe: { ...SessionProject, endpoint: Schema.String },
	ReviewAuthoringApprove: { ...SessionProject, endpoint: Schema.String },
	ReviewCapture: {
		cause: Schema.optionalKey(Schema.Literal("external_automation")),
		correlationId: Schema.optionalKey(Schema.String),
		endpoint: Schema.String,
		...Project,
		reviewSetPath: Schema.String
	},
	ReviewHistory: { ...Project },
	ReviewShow: { runPath: Schema.String },
	MapCapturePlanValidate: { planPath: Schema.String, ...Project },
	MapCaptureInspect: { planPath: Schema.String, ...Project },
	MapCaptureRun: {
		captureBackend: Schema.optionalKey(
			Schema.Literals(["lit_camera_tiles", "scene_capture_tiles", "viewport_high_resolution"])
		),
		correlationId: Schema.optionalKey(Schema.String),
		endpoint: Schema.String,
		openMap: Schema.optionalKey(Schema.Boolean),
		levels: Schema.optionalKey(
			Schema.Array(Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)))
		),
		planPath: Schema.String,
		...Project,
		tilesPath: Schema.optionalKey(Schema.String)
	},
	MapCaptureRuns: { planId: Schema.String, ...Project },
	NiagaraPreview: {
		background: Schema.optionalKey(Schema.Literals(["default", "dark", "light"])),
		profile: Schema.optionalKey(
			Schema.Literals(["ground_impact", "projectile", "aura", "environment"])
		),
		renderMode: Schema.optionalKey(Schema.Literals(["transparent", "scene"])),
		cameraMode: Schema.optionalKey(Schema.Literals(["saved", "auto_fit"])),
		exposureCompensation: Schema.optionalKey(
			Schema.Number.check(Schema.isBetween({ minimum: -8, maximum: 8 }))
		),
		cameraPadding: Schema.optionalKey(
			Schema.Number.check(Schema.isBetween({ minimum: 1.05, maximum: 3 }))
		),
		captureMode: Schema.optionalKey(Schema.Literals(["component_only", "full_scene"])),
		durationSeconds: Schema.optionalKey(Schema.Number),
		engineRoot: Schema.optionalKey(Schema.String),
		frameCount: Schema.optionalKey(PositiveInt),
		height: Schema.optionalKey(PositiveInt),
		outputRoot: Schema.optionalKey(Schema.String),
		pluginDescriptor: Schema.optionalKey(Schema.String),
		projectDescriptor: Schema.String,
		runId: Schema.optionalKey(Schema.String),
		simulationFramesPerSecond: Schema.optionalKey(PositiveInt),
		startSeconds: Schema.optionalKey(Schema.Number),
		systemObjectPath: Schema.String,
		width: Schema.optionalKey(PositiveInt)
	},
	PluginsList: { manifestPath: Schema.String },
	PluginsVerify: { artifactPath: Schema.optionalKey(Schema.String), manifestPath: Schema.String },
	PluginsInstall: {
		artifactPath: Schema.optionalKey(Schema.String),
		manifestPath: Schema.String,
		...Project
	},
	PluginsBuild: {
		architecture: Schema.String,
		buildId: Schema.String,
		compiler: Schema.String,
		compilerVersion: Schema.String,
		engineRoot: Schema.String,
		engineSourceCommit: Schema.optionalKey(GitCommit),
		maximumBuildSeconds: PositiveInt,
		outputDirectory: Schema.String,
		platform: Schema.String,
		pluginIds: Schema.Array(Schema.String).check(Schema.isMinLength(1)),
		sourceArtifactDigest: Schema.String,
		sourceArtifactPath: Schema.String,
		sourceManifestDigest: Schema.String,
		sourceManifestPath: Schema.String,
		toolchain: Schema.String,
		toolchainVersion: Schema.String,
		targetTriple: Schema.optionalKey(Schema.String),
		unrealVersion: Schema.String
	},
	PluginsCacheInstall: {
		artifact: PluginVariantRequest,
		artifactDigest: Schema.optionalKey(Schema.String),
		cacheOnly: Schema.Boolean,
		cacheRoot: Schema.String,
		manifestDigest: Schema.optionalKey(Schema.String),
		pluginIds: Schema.Array(Schema.String).check(Schema.isMinLength(1)),
		releaseVersion: ReleaseVersion,
		source: Schema.String
	},
	PluginsCacheList: { cacheRoot: Schema.String },
	PluginsCacheVerify: {
		cacheRoot: Schema.String,
		releaseVersion: ReleaseVersion,
		variantIdentity: Schema.optionalKey(PluginVariantIdentity)
	},
	PluginsPrune: {
		cacheRoot: Schema.String,
		releaseVersion: ReleaseVersion,
		variantIdentity: Schema.optionalKey(PluginVariantIdentity)
	}
});

export type CliCommand = typeof CliCommand.Type;
