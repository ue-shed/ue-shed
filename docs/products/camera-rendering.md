# Shared camera rendering

`@ue-shed/cameras` renders independent world-space cameras in an Unreal **editor world** through
`CameraRenderer.open` or the one-shot `renderCamera`. Both use the same native ownership and
restoration lifecycle as Review previews, final Review captures, and map captures. Play and Simulate
must be stopped. Workbench is optional.

For actor context or bounded map areas, use `renderPreparedCamera` with
[`@ue-shed/world`](world-preparation.md). Native `camera_regions` and Data Layer preparation also use
the shared `UEShedWorld` manager. Install matching Core, World and Cameras plugins.

For a caller-managed tile workflow, compose the session with
[map tile source helpers](map-tile-sources.md). Choose individual tiles or larger blocks separately
for each zoom, consume exact crop rectangles and optionally derive parents. Rendering policy,
encoding, scheduling and publication remain caller-owned.

## Public API

Open the map separately, discover `cameras.render-session.v1`, and call `capabilities()` and
`preflight(request)`. Preflight reports all known blockers without acquiring ownership. Begin
revalidates because editor state can change after preflight. Unsupported settings are rejected;
there is no automatic renderer fallback.

```ts
import { randomUUID } from "node:crypto";
import { Effect, Layer } from "effect";
import { RemoteControlClientLive } from "@ue-shed/unreal-connection";
import {
	CameraRenderer,
	CameraRenderSessionId,
	CameraFrameOperationId,
	cameraRenderContract,
	cameraRendererLayer,
	readCameraFrameArtifact,
	type CameraRenderSessionRequest
} from "@ue-shed/cameras";

// endpoint, mapPath, projectName, projectRoot and cameras come from the caller.
const request: CameraRenderSessionRequest = {
	contract: cameraRenderContract,
	sessionId: CameraRenderSessionId.make(randomUUID()),
	expectedMapPath: mapPath,
	expectedProjectName: projectName,
	leaseMs: 120000,
	maximumFrames: cameras.length,
	policy: {
		renderer: {
			kind: "editor_viewport",
			strategy: "high_resolution_screenshot",
			profile: "lit",
			vignette: "project",
			fog: true,
			volumetricFog: true
		},
		exposure: { mode: "project_auto" },
		settling: { minimumFrames: 32, timeoutMs: 120000 },
		time: "live_editor",
		preparation: {
			geometry: {
				mode: "camera_regions",
				maximumRegions: 64,
				extent: { x: 10000, y: 10000, z: 10000 }
			},
			dataLayers: []
		}
	}
};
const layer = cameraRendererLayer(endpoint).pipe(Layer.provide(RemoteControlClientLive));
const artifacts = await Effect.runPromise(
	Effect.scoped(
		Effect.gen(function* () {
			const renderer = yield* CameraRenderer;
			const session = yield* renderer.open(request);
			const outputs = [];
			for (const camera of cameras) {
				const frame = yield* session.capture({
					contract: cameraRenderContract,
					sessionId: session.id,
					operationId: CameraFrameOperationId.make(randomUUID()),
					camera,
					size: { width: 1280, height: 720 }
				});
				outputs.push({
					frame,
					artifact: yield* readCameraFrameArtifact({ projectRoot, frame })
				});
			}
			return outputs;
		})
	).pipe(Effect.provide(layer))
);
// Restoration has succeeded. Publish these validated bytes and evidence to caller-owned storage.
```

Use `renderCamera({session: request, frame})` with the same layer for one frame. It opens and closes
the same scoped session. `session.progress` is a bounded stream of preparing, exposure warmup,
frame warmup, and capturing observations. Use Effect interruption to cancel; scope exit closes the
native owner. Session finalizer failures include the capture and restoration causes. The one-shot
API exposes them as `CameraRenderError`; scoped callers should handle the full Effect exit cause.

An `AbsoluteCamera` contains location, rotation, and either
`{kind: "perspective", horizontalFieldOfView: 60}` or
`{kind: "orthographic", width: 2400}`. Unreal uses centimeters, degrees, and horizontal field of
view. Output aspect ratio comes from width/height. Frames contain no actor identity.

The CLI uses the same one-shot implementation:

```sh
ue-shed camera render request.json --endpoint http://localhost:30010 --project /path/to/project --output new.png
```

`request.json` contains `{session, frame}`. The CLI validates the request, waits for restoration,
validates PNG dimensions and staging confinement, hashes the bytes, and writes a new output file
exclusively. It prints the artifact hash and rendering evidence. It does not overwrite an existing
file or open a map implicitly.

## Policies and capability limits

| Policy                            | Editor viewport                        | SceneCapture2D                                                 |
| --------------------------------- | -------------------------------------- | -------------------------------------------------------------- |
| Projection                        | Perspective, orthographic              | Perspective, orthographic                                      |
| Profiles                          | Lit, observation                       | Full fidelity, seam stable, SceneCapture defaults, observation |
| Exposure                          | Project auto, fixed EV100, meter once  | Project auto, fixed EV100                                      |
| LOD distance scale                | Unsupported                            | Explicit 0.1–100                                               |
| Vignette                          | Project or disabled                    | Profile/project behavior                                       |
| Editor previews (opt-in)          | Supported                              | Supported                                                      |
| Review depth assessment and Clear | Unsupported; Natural remains available | Existing assessment and component-list Clear                   |

Observation disables post processing and rejects exposure overrides. Fixed EV100 clamps exposure
while retaining project compensation. Meter once warms an explicit reference camera and locks its
measured exposure for the session. It does not re-meter each tile. `settling.initialView`, when
present, warms an explicit camera once before metering or frame settling; this preserves the Lit
map overview warmup even with a caller-specified EV. Settling has explicit frame and time bounds.
Evidence records the frames actually requested and elapsed time, with `convergence: not_assessed`.
Frame counting does not prove shader, temporal, lighting, or texture convergence.

For editor-viewport captures, optional `renderer.screenshotWarmupFrames` selects **1–256** native
high-resolution screenshot frames. These run in Unreal's output-sized screenshot viewport and are
separate from `settling.minimumFrames`, which warms the ordinary editor viewport. Omitting the
field preserves the engine/project's `r.HighResScreenshotDelay` setting. A larger output image does
not guarantee full-resolution internal rendering; editor screen-percentage settings still apply.

Discover `capabilities.highResolutionScreenshot.maximumWarmupFrames` before choosing the setting.
The SDK selects `GetCameraRenderCapabilitiesV2` only when the Core manifest advertises
`cameras.render-session.capabilities.v2`. The original `GetCameraRenderCapabilities` response
retains its previous schema so existing strict v1 clients can discover and render unchanged policy.
The SDK rejects missing or insufficient support before acquiring the editor, and SceneCapture
policies reject the field. For example, an adopter may combine `screenshotWarmupFrames: 128` with
its independently chosen outer settling count for a qualified 4K overview, or use 32 native frames
after reviewing its content. This is an explicit caller choice rather than a quality preset.

For sharper and faster viewport captures, choose `strategy: "offscreen_viewport"` with
`resolution: "native"` and `lod: "highest"` or `"natural"`. The editor draws the locked camera
straight into an offscreen target of the requested size every settling frame, so temporal
anti-aliasing builds up at output size, editor screen percentage stays at 100%, and an editor in the
background keeps rendering in real time. The PNG is written off the game thread. `highest` draws
meshes with discrete LODs at LOD 0 for that view only, without changing any console variable; Nanite
meshes keep choosing their own detail. Discover support
with `capabilities.offscreenViewport` (`GetCameraRenderCapabilitiesV3`, advertised as
`cameras.render-session.capabilities.v3`); the SDK refuses the strategy before acquiring an editor
whose plugin lacks it.

The native override applies only while an owned screenshot is pending. Its original value and
console priority are restored after every frame and on cancellation, lease expiry or world cleanup.
If another tool changes the value or priority during that capture, cleanup preserves that tool's
setting and reports the loss of restoration. Frame policy evidence and capture reuse identity
include the requested setting. This does not resize the ordinary viewport or control its internal
rendering percentage.

`freeze_materials_and_ticks` uses the existing owned editor freeze after initial warmup/metering.
It freezes the supported material clocks and actor/component ticks; it does not initialize a game
or guarantee that every engine subsystem stops advancing. No arbitrary CVar bag is accepted.

### Editor previews

Renders use game view, so Unreal hides every primitive whose owner actor is editor-only. That
includes child actors that a `ChildActorComponent` spawns for an editor-only owner. For example, a
spawn volume that previews what will spawn there renders as empty space. Set the optional
`renderer.editorPreviews: true` on either renderer to show those child actors. Omitting it is the
same as `false`.

```json
{
	"kind": "editor_viewport",
	"strategy": "high_resolution_screenshot",
	"profile": "lit",
	"vignette": "project",
	"fog": true,
	"volumetricFog": true,
	"editorPreviews": true
}
```

The plugin follows Unreal's own rule. A child actor qualifies if its `ChildActorComponent` or that
component's owner is editor-only; nested children of a revealed preview also qualify. For the
session, only those child actors lose their editor-only flag and get new render proxies. Owners
stay editor-only, so their own components and visualization stay hidden. Other editor-only
actors, billboards, volumes, gizmos and selection also stay hidden. Components inside a preview
keep their usual game visibility, so components hidden in game stay hidden. Each frame rescans for
previews, so children recreated by a construction script are shown too. A child actor class that
overrides `IsEditorOnly()` cannot be revealed and stays hidden.

The flag is restored on close, failure, cancellation, lease expiry, world change, Play startup and
plugin shutdown. It is serialized, so the plugin writes the original value back before saving a
revealed actor (including autosave) and reveals the actor again after the save. Revealing it
neither dirties the map nor records a transaction. Check the `editorPreviews` capability first.
Plugins without it reject the field, and `CameraRenderer` reports `unsupported_capability` before
opening a session. When enabled, frame evidence includes
`editorPreviews.revealedChildActors`, the number of preview child actors shown in the loaded
world. Zero means none were loaded; it does not say whether any were in view.

`reviewCaptureRenderPolicy(saved, renderer)` keeps a saved `editorPreviews` when a capture run picks
another renderer (for example the high-resolution screenshot), unless that renderer sets the field
itself. The native camera panel previews honour the same field, so they show what capture will.

#### Live previews

The provisioned live feed takes the same opt-in, so a host's live preview can match its captures:

```ts
ensureProvisionedCameras(endpoint, cameras, {
	expectedMapPath,
	previewFps: 1,
	editorPreviews: true
});
```

It reveals the same child actors with the same rule. The plugin rescans before each batch of
preview frames, so it also catches children that a construction script respawns. The reveal holds
while the feed's cameras exist with the option on. It is restored when the feed is cleared or
reprovisioned without the option, when the world is cleaned up or the map changes, when Play starts,
and on plugin shutdown. After Play ends, the feed's next editor frame reveals the previews again. A
play world has no editor previews, so a feed provisioned there reports zero. The same save handling
applies: saves, including autosave, write the original flag.

Render sessions, camera panel previews and the live feed share one reference-counted reveal. A child
stays revealed while any of them holds it, and its flag is restored only when the last one releases
it. Closing a render session while the live feed shows editor previews leaves the feed's previews
on screen, and clearing the feed during a session leaves the session's frame unchanged.

The request uses provisioning version 5 only when `editorPreviews` is `true`. Omitting it or passing
`false` sends the same version 3 or 4 request as before. A plugin with support echoes version 5 in
every response, failures included, and its status carries `editorPreviews.revealedChildActors`
while the feed shows previews. `getCameraStatus` reports the same field. Older plugins ignore the
field, so `ensureProvisionedCameras` fails with `ProvisionedCameraError` code
`unsupported_capability` instead of streaming previews that silently lack it. That matches how
renders report a missing `editorPreviews` capability. The older plugin has already provisioned the
cameras by then; to fall back, retry without the option. A runtime build without the editor module
rejects the option with `editor-previews-unavailable`.

`camera_regions` owns bounded World Partition loader references around the frame camera, or around
the explicit frame `region` override. The caller chooses extents that include the visible scene;
this is not frustum inference. Up to 64 distinct regions can be held until session close. A
non-partitioned world's existing geometry stays loaded. A metering/initial reference outside these
regions requires the caller to include that area in the supplied region. `preserve_loading` changes
no geometry loading and rejects frame region overrides.

Data Layer requirements identify existing assets and explicit loaded/visible states. Native
preflight rejects missing layers and duplicate identities, including asset-path aliases. Begin
verifies effective hierarchy state; callers must explicitly include required parent layers.
Restoration releases only owned region references and restores the layer settings it applied.
Independent editor loading responsibility is retained. Preparation evidence is deliberately partial:
it records held regions and applied layers without claiming complete scene visibility. There is no
studio lighting convention, gameplay bootstrap, or Play dependency.

## Ownership, failure, and artifacts

One native owner spans clients and workflows, including legacy Review and map adapters. The viewport
state machine was extracted from Lit map capture; there is no second viewport manager. It restores
the owned camera lock, transforms, projection, show flags, exposure, input, realtime override,
screenshot configuration, freeze, editor-preview flags, Data Layers, and region references on completion, failure,
cancellation, lease expiry, world change, Play startup, and plugin shutdown. External ownership
changes are reported as restoration failures rather than overwritten. Map dirty state is observed,
not forcibly cleared. No map is saved by rendering.

Begin refuses ownership held elsewhere without acquiring anything. `editor_busy` means another
render session (or an unrelated screenshot) owns the editor. `authoring_open` means a camera set is
open in the editor; close it, then retry. `isEditorOwnershipRejection` identifies both, and Review
capture reports them as retry-safe view failures carrying the native message and recovery. Plugins
before 0.9.1 report an open camera set as `editor_busy`. `@ue-shed/cameras` before 0.9.1 does not
decode `authoring_open` and reports it as `render_connection_failed`; upgrade the package with the
plugin.

Begin is idempotent for an active identity with identical input. Frame operation IDs cannot be
reused for different input. Lost Start responses are reconciled by polling the same ID. The TS
session renews its lease while scoped; raw clients must renew by polling or repeating Begin. The
native watchdog bounds abandoned ownership to the requested 1–120 second lease. Deadlines are
checked between engine operations; synchronous Unreal loading and render calls cannot be preempted
mid-call. A stalled editor cannot service its watchdog until its game thread resumes.

Native staging retains at most 64 results per session and nine sessions, for at most 120 seconds
after each result, subject to earlier capacity eviction or shutdown. Consume staging promptly;
it is not durable storage. Expired identities cannot silently recapture. PNG paths remain beneath
`Saved/UEShed/CameraRenderStaging`. `readCameraFrameArtifact` validates real paths, byte count, PNG
header dimensions, and computes SHA-256. Review and map repositories additionally own publication
and immutable manifests. Publication follows successful restoration.

Evidence records effective camera, resolution, complete policy, exposure, preparation, settling,
dirty observations, and engine/plugin versions. `cameraRenderReuseIdentity` includes camera,
resolution, region, policy, renderer contract, engine/plugin versions, a caller-supplied scene
revision, and workflow identity. A downstream cache must include scene/content revision and Review
assessment/Clear settings in its workflow identity. Camera equality alone cannot establish reusable
pixels. Review and map runs remain immutable and do not automatically reuse older captures.

## Review, maps, and downstream adoption

Actor bounds remain an authoring dependency. A fixed approved pose bypasses actor realization at
capture; missing actor provenance yields `unresolved_actor` and unavailable assessment/Clear while
retaining Natural. A moved actor cannot move that camera. Target-relative viewpoints explicitly
resolve their actor and fail if unavailable. Review's saved pose document remains perspective;
orthographic cameras are available through the shared API and map workflows.

Review Set 1.3 adds `CaptureProfile.renderPolicy`. Preview and final capture use that same policy;
their deliberately different output sizes are recorded in preview realization and Capture Run 1.6
evidence. Capture wire 1.6 uses separate realization, render, and inspection stages. Legacy Review
Sets remain readable and absent policy resolves to historical SceneCapture defaults, project auto
exposure, one frame, live editor time, and preserved loading. Legacy wire 1.0–1.5 still works through
the shared native lifecycle. The existing saved-position retry remains available for legacy/custom
capture ports; it does not weaken actor-relative semantics or manufacture renderer evidence.

Map modes retain their distinct algorithms: `lit_camera_tiles` keeps one shared session across
four-tile batches, 512 overview warmup frames, 128 settling frames, shared exposure and owned freeze;
`viewport_high_resolution` remains the experimental bounded whole-level render-and-slice path;
`scene_capture_tiles` retains profiles, LOD scaling, seam-stable oversampling and bounded PNG encoding.
Map manifest 1.1 includes the actual renderer policy/evidence for each source render. Cropped,
downsampled and sliced tile dimensions are recorded separately from source frame dimensions.

Map capture responses honor the requested wire minor: 1.0 omits rendering evidence and 1.1 includes
it. The remote adapter requests 1.1 evidence from plugins advertising `cameras.render-session.v1`
and downgrades to 1.0 for released plugins. Legacy Lit release results may contain only
`{ released: true }`; shared-renderer plugins must explicitly report successful restoration.

Downstream hosts should install the **0.7.0** `@ue-shed/cameras`, protocol and connection package
set and the matching UEShedCore/UEShedCameras plugin bundle. Released 0.6.0 does not contain
`cameras.render-session.v1`. Negotiate that capability and the render contract instead of assuming
a descriptor version is sufficient. The original development validation used an unreleased build
reporting descriptor 0.6.0; release validation must use the matching 0.7.0 artifacts.

Downstream hosts can save a 1.3 profile policy, use `previewReviewCandidate` while authoring, and use
`captureReviewSet` for final views. For standalone absolute cameras it can use `renderCamera` or
`CameraRenderer.open` directly. They should show preparation/settling progress, preserve typed failure
and restoration context, and include the resolved policy in reuse keys. No Workbench integration or
studio-specific plugin is required. This change does not publish a release.

See [live validation and visual differences](../research/shared-camera-rendering-2026-09-08.md).

## Host settings

`makeCameraRenderer(client, endpoint, options)` and `cameraRendererLayer(endpoint, options)` take
optional `CameraRendererOptions`; `captureRenderedReviewView` passes its `renderer` argument through:

- `requestTimeout` (default 30 seconds) is the longest wait for one Remote Control call. Unreal
  renders the high-resolution screenshot warm-up and the shot in one game-thread call and answers
  nothing meanwhile, so a frame status check can outlast it. A status check that times out is sent
  again until the frame deadline; other calls fail as before.
- `frameDeadlineMargin` (default 30 seconds) is how long a frame may run past
  `settling.timeoutMs`. A frame that passes the deadline fails as `settling_timeout` with
  `nextStep: "reconcile"`.

Clouds are policy, like fog: set `renderer.clouds` (or `render.effects.clouds` in a 1.3 map
capture plan) to `false` to keep volumetric clouds out of a capture. Absence keeps the editor's
setting.

## Authored actor visibility

An optional `policy.visibility` contains loaded-actor hide/protect lists. Check the `authoredVisibility`
capability first. A hidden actor is left out with every component it draws and the child actors
those components spawned, whatever the material, Nanite meshes included. Terrain is not supported yet, and
an actor that draws nothing has nothing to leave out; these and missing, unloaded or ambiguous
references fail explicitly. The capability's `geometry` value names the first proven scope and is
kept unchanged for strict clients, so ask preflight about a particular actor. Protection overrides hiding, including
GUID/path aliases that resolve to the same actor. Exclusions are per view or SceneCapture component;
actor visibility flags and map packages are not changed. Frame evidence includes the exact policy
and resolution diagnostics. Review labels these outputs Authored; Pure cannot carry exclusions.
