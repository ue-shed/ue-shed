# Map Review capture contract v1

The checked-in JSON Schemas in this directory are the language-neutral authority for the stable
editor wire surface shared by TypeScript and UEShedCameras: capture request/response, optional
assessment capabilities, and selection / subject-inspection response. TypeScript Effect codecs in
`@ue-shed/cameras` and the Unreal C++ companion must remain conformant with them.

Portable Review Set / Capture Run documents and Workbench IPC remain TypeScript-owned Effect schemas
in `@ue-shed/cameras`. They are deliberately outside this JSON authority while Map Review authoring
recovery, live preview, and World Scout streaming plans remain active.

Minor version 6 requires an explicit shared `renderPolicy` and records `renderEvidence`. Fixed
world-space cameras can return `unresolved_actor` provenance without a projection when their subject
is unavailable. Actor-relative requests still require realization. The first-party adapter uses
the separate realization/render/inspection contracts under `cameras/render/v1`; the legacy native
CaptureReviewView method also delegates rendering to that lifecycle. Older wire minors retain their
subject/projection requirements. No renderer fallback is implied by a minor-version upgrade.

Minor versions 0–1 accept the original actor plus approved-world-pose request. Minor version 2 adds
actor or oriented-bounds subjects, world-fixed or actor-relative viewpoints, and a requested
visibility-assessment method. Minor version 3 keeps those inputs but makes the editor response a raw
visibility measurement: the plugin reports what it observed and does not assign a product-facing
`clear`, `partial`, or `blocked` classification. Version 2 responses remain readable with their
original engine-produced classification. Minor version 4 adds one optional Clear companion to the
same capture operation. Its request carries only an effective producer instruction (`isolate_target`
or bounded `hide_explicit` actor paths); consumer policy, thresholds, and presentation remain
outside the wire contract. Minor version 5 adds the durable `actor_guid` subject locator. The GUID
is Unreal's authored actor GUID (`FGuid::UniqueObjectGuid`); a last-known actor path is diagnostic
evidence only and is never used as an identity fallback.

Producers accept every complete, schema-valid 1.x request through the highest minor they advertise.
They echo the accepted request minor in both success and failure responses. Missing, fractional,
negative, or future minors; unknown major versions; minor-feature contradictions; and excess fields
are rejected deterministically. Once a request supplies an operation ID and view ID, a structured
failure retains those identities even when contract negotiation fails.

The editor resolves an actor-relative pose atomically from the actor's current transform. Its
response records the resolved target, exact effective world pose, projection, bounded visibility
measurement, staged Pure image, optional staged Clear companion, duration, and map-package dirty
state. The companion reports its explicit component-list intervention and restoration outcome; a
Clear failure retains Pure evidence as a typed partial result. Current Capture Runs preserve that raw
measurement. `@ue-shed/cameras` provides an optional pure classification helper only when a consumer
supplies its own thresholds; UE Shed does not prescribe defaults. Capture Run v1.2 classifications
remain readable after migration as explicitly legacy interpretation rather than current evidence.

For version 3 actor requests, `automatic` resolves to a bounded render-truthful depth comparison.
The editor makes one full-scene depth capture and one subject-only depth capture at no more than
320×180, then reports the fraction of subject-depth pixels that remain visible in the full scene.
The method records its version and limitations; translucent or otherwise non-depth-writing subjects
fail assessment instead of producing a fabricated percentage. Explicit `ray_samples` remains
available as a cheaper diagnostic because collision and rendered visibility can disagree.
Unprojectable or fully offscreen v1.3 requests also return `not_assessed`, with the projection
diagnosis preserved separately. Oriented-area requests return `not_assessed`; area contents are not
treated as blockers. The requested subject-mask method remains unsupported.

`assessment-capabilities.schema.json` describes an optional producer fact report. It records which
requested assessment methods are supported by this editor, their effective method/version, and the
maximum depth-comparison render size. It does not select a method, classify a measurement, or set
consumer visibility thresholds; callers may ignore it and use capture responses alone.

Staged files are not durable evidence. A trusted host validates that every path is beneath
`Saved/UEShed/ReviewStaging`, hashes and copies each PNG into an immutable Capture Run, then deletes
the staged files. The editor capability never accepts an arbitrary output path.

Requests and responses declare `ue-shed-review-capture` contract major version 1. Expected failures
are structured, include recovery guidance and retry safety, and never masquerade as captured images.

`selection-response.schema.json` defines the adjacent editor-only spatial-authoring observation. It
returns one selected actor's normalized bounds and optional active perspective viewport, or a typed
no-selection, multiple-selection, or editor-unavailable failure. The same schema file also documents
subject-inspection failures (`map_mismatch`, `subject_not_found`); TypeScript keeps ambient selection
and subject-inspection as separate Effect unions that both conform to this JSON envelope. Candidate
generation and approval are deliberately outside this wire contract.

Selection minor 2 adds `subject_unloaded`: an actor GUID that a World Partition map knows by its
descriptor but has not loaded. It carries `unloadedSubject` (the GUID, world preparation's
`containerId`, label, editor bounds or `null`, data layer instance names, whether it is spatially
loaded, and Unreal's unloaded reason) so a host can load the region and inspect again.
`subject_not_found` still means no loaded actor and no descriptor: a deleted or unsaved actor. Only
that failure uses minor 2; every other response keeps minor 1. Actor-relative realization and Review
capture report the same distinction with the code `subject_unloaded`.

Change a wire shape in this order:

1. Edit the authoritative JSON Schema and add or update language-neutral conformance fixtures.
2. Update the Effect runtime schema until `pnpm --filter @ue-shed/cameras contract:check` passes.
3. Update the UEShedCameras producer and run `pnpm check:unreal` (review lane) on a trusted UE 5.7
   runner with Remote Control connected.
4. Switch consumers only after both producers pass.

Do not generate these files from TypeScript. That would reverse the authority established by ADR 0002.

Capture 1.7 adds `authoredVisibility` and separately named `authored` artifacts with `authoredEvidence`.
Natural-only, authored-only and paired output require exactly their requested variants. Paired output
retains natural assessment and shared exposure; authored-only does not fabricate a natural score.
Semantic validation requires evidence to match the saved policy and forbids exclusions on Pure.
Legacy 1.0-1.6 and Clear remain readable. Review Set 1.5 and Capture Run 1.7 persist the new state.
