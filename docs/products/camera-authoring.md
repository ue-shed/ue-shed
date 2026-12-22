# Camera arrangement authoring

Camera-flow steps 1–5 provide scoped arrangements, native editing, culling, synchronization, and approval into
a capture-only Review Set. The public owner is `@ue-shed/cameras`. The CLI and optional Unreal menu
use the same ports; Workbench is not required.

Workbench's Map Review uses the same public camera ports. Choose **New camera set** from an actor
or Unreal selection, or **Open camera set** to reopen an editable arrangement. No pre-existing Review
Set is required: explicit first-camera creation also creates an empty map-scoped Review Set with
default capture settings, using the public `createMapReviewSet` workflow and a fresh non-overwriting
identity. Merely browsing or selecting an actor writes nothing. The camera strip,
preview, and Framing/Layout/Visibility/Capture inspector expose set defaults and camera exceptions.
Choose a preset in the creation form to start with all of its cameras, rather than first creating one.
**Edit in Unreal** materializes the whole set as editable native cameras, pilots the chosen camera,
and opens the optional menu. **Save views** publishes the set
into the existing Review Set and capture workflow. Drafts persist under the project `.ue-shed/camera-sets`.
This uses the existing camera coordinator; the proposed standalone sync primitive is not required.
The Workbench authoring workspace currently requires the optional authoring bridge capability.

**Saved views & captures** opens the library of saved-view collections. **Open camera draft**
opens editable camera setups; **Choose capture collection** changes the saved-view destination.
Opening one selects the publication destination and makes its saved camera drafts available; older
published Views do not imply that an editable draft exists. The library offers **Return to set** for
the already active collection. When no collection is active it offers **New camera set** instead of
a disabled sibling-creation form. Create/open failures are visible inline, and background refreshes
neither erase operation failures nor preserve obsolete prerequisite errors.

The native FOV Enter/focus regression from the baseline walkthrough has been fixed.

Native numeric fields support exact typing and Ctrl-drag for finer adjustments. **Distance (1 = fits
subject)** is a multiplier of the fitted distance (1 fits the subject; 2 moves twice as far away).
Its normal drag range is 0.25–3; exact typed values retain the supported 0.01–100 range.
**Margin (% per side)** is the empty space kept on each side of the subject as a percentage of the
frame; the contract stores it as a fraction (12% is `0.12`), with a 0–45% range. The scope line reads
"Editing 1 selected camera" or "Editing N selected cameras". Position offsets are centimeters and
angles are degrees.
Height, aim offsets, dolly, and world-Z dragging scale with the subject's longest dimension:
a field-width drag moves about one subject length. Ctrl reduces movement to one tenth, Shift
increases it tenfold, and exact typed offsets remain available. The drag range follows the
current offset so large existing values do not jump back into a fixed range.
Moving a camera manually preserves its pose. When only manual cameras are in scope, live
world-space X/Y/Z and pitch/yaw/roll replace fitted framing controls; aim controls are hidden.
Mixed scopes retain framing and aim for the fitted cameras alongside manual-pose readouts.
Checking cameras switches to Selected cameras, so an unrelated manual camera does not prevent
editing the checked fitted cameras. Whole set remains an explicit choice for shared defaults.
These values and FOV follow native observations every 200 ms, including while a host save is pending.
FOV remains editable when synchronized.
Select one manual camera and choose **Restore fitted position** to move it back to its computed
placement and restore those controls. Dolly and world-Z moves still work for manual cameras.

**Save views**, the primary footer button, saves every camera in the current set as a capture-ready
view, including its pose, visibility, and capture policy. It updates existing views with the same
IDs. It does not render images or publish online. Drafts continue to autosave independently; later
draft changes require saving the views again to update the Review Set. Beside it, the native footer
reports how many views are not saved yet, or "All views saved". Native panel text says "views"
rather than "Review Set".

The capture dialog defaults to **Unreal high-resolution screenshot**, using the public cameras
API's editor-viewport renderer and Unreal's `TakeHighResScreenShot` at the saved resolution.
The capture plan shows the effective renderer, exposure mode, and settling frames. The explicit
per-run choice preserves saved exposure/loading settings and the saved `renderer.editorPreviews`,
and uses at least eight settling frames.
**Use saved profile renderer** retains the profile's renderer, including historical SceneCapture2D
defaults for profiles without an explicit policy. No renderer fallback occurs on failure, and the
per-run choice does not rewrite saved profiles. Quick native preview tiles remain SceneCapture snapshots.

## Plugin boundary

```mermaid
flowchart LR
  Menu[UEShedCameraAuthoring: optional menu] --> Bridge[UEShedCameraAuthoringBridge: optional editor bridge]
  Bridge --> Cameras[UEShedCameras: rendering and editor ownership]
  Host[Camera package: durable draft coordinator] <-->|unreal-rc| Bridge
  CLI[CLI or studio host] --> Host
```

Enable `UEShedCameraAuthoring` for the reference menu, or enable only
`UEShedCameraAuthoringBridge` for a studio's own native menu. Both are editor-only. Open **Window →
Cameras (UE Shed)** (in the Level Editor section; menu search finds it by "camera" or "UE Shed")
to create or edit a set. It opens as a **Cameras** tab. For creation, keep a camera setup host connected to
the same project (Workbench provides one in the background; its Map Review page need not be open).
Select one subject in the viewport/Outliner, choose **Single**, **Four sides**, **Front arc**, or
**Full orbit**, then **Create N cameras**. Count/angles and an optional name are available before creation.
The host persists the complete draft before attaching all its native cameras; no pre-existing Review
Set is required. Missing hosts, invalid selections, and failed writes are visible rather than silent.

Once editing, a resizable split panel keeps cameras and their **Select/Pilot** controls on the left,
with a separately scrolling inspector on the right. **Select** selects that camera and frames it
together with its subject in the active viewport, as pressing F would; it never locks the viewport.
While piloting, **Select** switches the pilot to that camera instead, so the viewport keeps looking
through a camera. **Pilot** remains the explicit way to look through and move a camera. Checking a
camera only changes the editing scope. Scope is a segmented Whole set/Selected cameras
control. Framing, Visibility, and Capture use native dock-tab styling with an active-tab indicator.
Framing values occupy a two-column grid; camera actions and visibility actions use compact rows.
Groups and advanced aim/placement controls remain collapsed until needed.
The native Capture tab bounds fixed exposure to EV100 −20 through 30 for typing and scrubbing.
Lower EV brightens the image. **Apply fixed** applies the value to the whole set;
**Restore default (automatic exposure)** returns to project automatic exposure while preserving
the other render settings. Native camera previews and review snapshots share fixed-exposure
overrides; restoring automatic exposure removes those overrides from the native cameras.
Numeric values support Unreal's click-drag scrubbing as well as typed input. Live framing edits
coalesce behind the host's single pending command; releasing the mouse retains the latest value
until it can be sent. A selection/scope/session change cancels unsent values rather than retargeting them.
**Change preset** previews additions/removals and requires acceptance before replacing cameras.
**See previews**, **Save views** (primary) and **Close set** stay in the footer. Transform and FOV editing
use Unreal's own viewport and Details panel, with native Undo/Redo.

Capture-only projects continue to enable Core+Cameras. The new `camera-authoring` source bundle preset
resolves the menu, bridge, Cameras, and Core dependencies; `map-review` retains its existing closure.
No authoring menu or bridge is needed to render approved cameras.

## Draft and command semantics

A `CameraArrangement` belongs to one subject actor in one project/map. Each camera has a stable ID,
destination View ID, generated direction, field overrides, and an optional pinned pose. Shared FOV,
distance scale, world-height offset, and framing margin affect only this arrangement. Separate actors
and separate arrangements on the same actor remain independent.

- `tune` changes shared settings. `override` replaces one camera's explicit override fields; omit a
  field from that replacement to resume inheritance.
- `pose` records native/manual editing. `poseChanged` pins placement; `lensChanged` changes only that
  camera's lens override. A lens-only edit does not pin placement. `unpin` resumes generated placement.
- `poses` imports a native editing snapshot atomically, including edits to inactive cameras and
  native duplication/deletion. Native Undo can restore the original camera and View identities;
  this explicit restoration is the exception to the normal retired-ID reuse restriction.
- `previewArrangementRegeneration` describes added, removed, and customized cameras.
  `regenerate` preserves exceptions for retained IDs, requires explicit acknowledgement before
  removing customized cameras, and forbids reuse of retired IDs.
- Every mutation names the arrangement, expected revision, and operation ID. Stale revisions and
  camera IDs outside the arrangement fail explicitly. Recent committed operation IDs are replayable;
  changing their input is an error. The store retains 256 operation outcomes.

Authoring supports 1–256 perspective cameras and the existing 16:9 approved-pose contract.
The fit calculation accounts for both horizontal and vertical FOV. Additional projection/aspect contracts are later work.

`migrateLegacyCameraArrangement` explicitly imports an existing authoring session. Callers supply a
camera/View identity for every retained candidate. Imported poses are pinned so migration preserves
the existing approved/draft framing. Legacy Review Set 1.0–1.3 reading remains supported.

Approval emits Review Set **1.4** for legacy drafts or **1.5** for explicit visibility output, with `view.authoring = { arrangementId, cameraId }`. This prevents
another arrangement from replacing an owned View. Other Views and their revisions are preserved.
Capture still consumes immutable approved poses; it never regenerates them from arrangement settings.

## Public service ports

`CameraAuthoringStore` exposes `create`, `load`, `mutate`, and `approve` as typed Effects.
`makeCameraAuthoringStore(path)` supplies atomic file writes, a cross-process writer lock, durable
operation outcomes, and an approval journal. Approval records the resulting Review Set and its export
intent together. Retrying the same operation repairs an interrupted export without issuing another
View revision. A changed export destination is a conflict, not an overwrite.

`CameraAuthoringBridge.call` accepts the language-neutral
[v1 wire contract](../../packages/protocol/contracts/cameras/authoring/v1/).
`makeCameraAuthoringBridge(client, endpoint)` implements it through the existing Unreal RC transport.
Discovery checks `cameras.authoring.v1`; missing-plugin, disconnected, protocol, busy, stale, and
unavailable conditions are typed.

`attachArrangementCamera(store, bridge, cameraId)` materializes every camera in the arrangement as
a transient, transactional native camera; `cameraId` chooses the initial active camera. Retained
camera IDs keep the same native actor through host updates and pilot switches. Choosing a new layout
adds/removes the corresponding actors after its proposal is accepted.
`synchronizeArrangementCamera({ store, bridge, attachment, approvalDestination })` performs one bounded
reconciliation step. It imports native changes, processes a native Save request, and applies the
confirmed host state. Native sequence checks prevent a newer gesture from being overwritten by an
old acknowledgement. Confirmed host updates do not generate native edit echoes.
Continued native movement can advance through that producer's retained committed edits while an
acknowledgement is in flight; an intervening host edit still requires explicit conflict resolution.
If the camera changes after Save but before the host observes it, the bridge cancels that Save request
and asks the author to review and Save again.

Hosts own scheduling and lifetime. Replacing the file store or inserting a future synchronization
layer does not require replacing Unreal RC or the native menu. This feature does not implement the
separate [generic authoring synchronization concept](../ideas/authoring-sync-layer.md).

`makeCameraSetupHost({ create })` supplies a separate public setup polling port. A host calls `poll`
with its bridge and project name on its own schedule and supplies durable creation through `create`.
The native setup queue holds one explicit actor/map/preset intent under a 30-second host lease.
The host caches its outcome before acknowledgement, so a lost acknowledgement does not repeat creation
within that host lifetime. Hosts call `close` during orderly shutdown to release setup immediately;
Workbench ties this to its Effect scope. Host loss interrupts pending setup instead of replaying a possibly committed
create; inspect saved sets before retrying. This is not crash-safe exactly-once creation.
Workbench-created native sessions do not start its otherwise hidden live-preview stream.

### Reopening a saved set from Unreal

After **Close set**, the panel returns to its setup page for the same subject. When the connected
host supports reopening, the page starts with **Open a saved set**: that subject's saved sets in the
current map, each with its name, camera count and an **Open** button, above the presets for a new
set. Hosts that cannot reopen get a one-line hint to open sets from the host app instead.

Hosts opt in with `makeCameraSetupHost({ create, open, sets })`:

- `sets()` returns the host's saved, reopenable sets as `CameraSetupSavedSet` values; build each
  with `cameraSetupSavedSet(arrangement)` from the saved `CameraArrangement`. Return the sets you
  can actually open (Workbench lists the active collection's sets for its map). The host lists at
  most every five seconds and again after each create/open outcome, and keeps its previous list if
  listing fails.
- `open({ id, arrangementId })` opens and attaches that saved arrangement exactly as the host's own
  "open camera set" does (load the draft, `attachArrangementCamera`, start its panel session). A
  failure message is shown in the panel; success returns the panel to editing.

The bridge filters the list to the single selected actor and map, so hosts need not track the
editor selection. Opening shares creation's queue, lease and outcome rules. Hosts that supply only
`create`, and older plugins, are unaffected; see the
[v1 contract](../../packages/protocol/contracts/cameras/authoring/v1/README.md) for the wire fields.

While the host is connected, moving/rotating any camera or editing its FOV automatically updates the
durable draft on the next reconciliation step, without **Save views**. Native Duplicate, Delete and
Undo/Redo also reconcile into the draft; at least one camera must remain. **Save views** is a separate,
explicit publication step for immutable reviewed poses. Unreal's selected-camera previews retain
the engine's own limits: selecting all cameras is not a promise of simultaneous live thumbnails.
Use the separate **See previews** panel for a whole-set review.

## CLI journey

The commands live under `ue-shed review authoring arrangement`. In this repository, prefix them with
`pnpm exec tsx scripts/ue-shed.ts`.

For a new actor, select it in Unreal, then run:

```sh
review authoring arrangement from-selection draft.json --endpoint http://localhost:30010
review authoring arrangement attach draft.json camera-1 --endpoint http://localhost:30010 --output approved.json
```

This starts with one fitted camera. Open the native panel to choose another layout or tune it.
The lower-level path for existing inputs is:

1. Write an input file containing `{ "arrangement": <CameraArrangement>, "reviewSet": <ReviewSet> }`.
   Use explicit project/map/actor locators and camera/View IDs. The checked-in
   [schemas](../../packages/protocol/contracts/cameras/authoring/v1/) describe every required field.
2. `review authoring arrangement create draft.json input.json`
3. `review authoring arrangement attach draft.json camera-a --endpoint http://localhost:30010 --output approved.json`
4. Edit the selected camera in Unreal, or use **Pilot camera** in the optional menu. Keep the CLI
   running; it reconciles every 200 ms and reports state changes.
5. Choose **Save views** in Unreal. The host approves the whole set into `approved.json`.
6. Interrupt the attach command to release all transient cameras. Restart either client and inspect with
   `review authoring arrangement show draft.json`. Existing Review capture commands accept the
   approved Review Set with Core+Cameras only.

Other commands are `patch draft.json command.json`, `approve draft.json approval.json`, and
`bridge request.json --endpoint <endpoint>`. Approval input is:

```json
{
	"operationId": "approve-camera-a-1",
	"expectedRevision": 3,
	"cameraId": "camera-a",
	"destination": "approved.json"
}
```

A shared-tuning command is:

```json
{
	"kind": "tune",
	"arrangementId": "subject-a-orbit",
	"expectedRevision": 2,
	"operationId": "tune-subject-a-3",
	"settings": {
		"distanceScale": 1.25,
		"fieldOfViewDegrees": 40,
		"heightOffset": 100
	}
}
```

## Ownership and recovery

One attached set owns the editor authoring lease. Detach before batch capture or another
attachment. The 30-second lease, map loading, PIE begin, loss of all cameras, and plugin shutdown
release all cameras and viewport ownership. Closing the authoring panel also detaches; closing only
the review panel leaves editing active. Transient cameras are not saved into maps.

Overlapping native/host edits report a conflict and retain both states. The CLI preserves a native
snapshot at `draft.json.native-recovery.json` when it exits. The bridge also preserves pending native
state under the project's `Saved/UEShed/CameraAuthoringRecovery/` when releasing an unacknowledged
camera. Recovery is explicit through the reviewed live-conflict or preserved-file operations below.
Do not automatically replay a stale native patch.

The file store reports a live writer as `busy`. Retrying automatically reclaims a confirmed dead
local owner. Ownership is installed atomically in a `.lock-v2` directory; concurrent recovery never
recursively removes another writer's lock. Foreign-machine, malformed, and legacy `.lock` records
fail closed. Use local storage and matching writer versions; network-shared authoring storage is
outside this contract. File transactions finish their commit and cleanup before Effect cancellation.

Workbench offers **Inspect pending camera edits**, with saved and native poses and an explicit
**Keep saved draft** / **Use pending Unreal edits** choice. The choice is guarded by the reviewed
host revision and native producer/gesture sequence. Moving a camera or changing the draft after
inspection requires another review. Neither choice publishes Views.

The same live operations are `inspectCameraRecovery` and `resolveCameraRecovery`. For a preserved
snapshot after lease expiry or shutdown, use `prepareCameraRecovery` and `restoreCameraRecovery`
while detached, then reattach. Recovery keeps the source snapshot and never automatically replays it.
The CLI exposes both journeys:

```sh
review authoring arrangement recovery-file draft.json native-recovery.json > proposal.json
review authoring arrangement recovery-file draft.json proposal.json --choice native
```

Inspect `proposal.json` before choosing `native` or `saved`. For a live session, use `recovery`
instead of `recovery-file` and supply `--endpoint`; it inspects the identified native session afresh.

## Verification and remaining scope

`scripts/test-camera-authoring.ts <new evidence directory>` launches an isolated generic project with
an explicitly configured engine root. It exercises piloting, native pose/lens edits, synchronization,
Save, disk restart, editor restart with the authoring plugins disabled, and capture of the exact saved
camera. It records JSON evidence and a PNG. Set `UE_SHED_UNREAL_ENGINE_ROOT` before running it.

The native proof now routes exclusions through real shared renderer sessions for both viewport and
SceneCapture. A loaded actor is left out with everything it draws: static, instanced and skeletal
meshes with opaque, masked or translucent materials, and the child actors its components spawned.
Nanite meshes are left out too. Terrain, actors that draw nothing and unloaded actors produce diagnostics instead of
silently omitting an exclusion.
Crash, explicit conflict/file recovery, lease expiry, replacement-menu adoption and 1/6/37-camera
fixture measurements are covered by the hardening runners. Larger production maps and broader
geometry remain unclaimed; see the [native evidence](../engineering/camera-authoring-native-proof.md).

## Arrangement editing and persistence

The optional Unreal panel shows the attached actor, camera count, active camera, and synchronization
state. Select a camera to edit its Transform and FOV in Details,
or pilot it in the Level Editor viewport. Camera selection in the panel is independent of the
Unreal actor selection used to choose blockers.

Choose an explicit editing scope: this actor's whole arrangement, a named group, or checked cameras.
Fields inherit from arrangement to group to camera. FOV, distance, height, elevation, yaw, margin,
and aim offsets are independently editable. Mixed selections show mixed scalar values; Inherit
removes only the chosen override. Native pose edits pin placement, while lens inheritance remains
independent. Dolly/world-Z moves deliberately pin affected cameras. Unpin resumes generated fitting.

Single, orbit, and arc layouts support 1-256 cameras. Layout and recipe imports first show added,
removed, and customized identities; accepting is a revision-checked operation. Retained identities
keep exceptions. Removing a draft camera does not delete its saved View: retired Views are listed,
and removing those saved definitions requires the explicit checkbox at arrangement scope.
Duplicate, reorder, rename, and add-from-current-viewport work without regenerating the set.

Draft changes autosave to the durable authoring document. Native **Save views** publishes the whole
open set; library scope commands and Workbench **Save views** can publish narrower scopes.
Other actors' Views cannot be included. Saved pose and effective
visibility lists are snapshots, so later group edits do not rewrite previous captures. Fixed exposure
can be set in the panel; saving creates a capture-profile snapshot without changing other Views'
profiles. Library/CLI `render_policy` commands accept the complete existing renderer policy.

Portable recipe JSON contains framing, group overrides and actor-relative manual positions, with
fresh camera/View identities allocated on import. It excludes actor locators, culling lists and saved
View ownership. Keep the draft to resume the exact actor setup; use a recipe to start another actor.
Recipe paths refer to the host running the package, not necessarily Unreal's machine.

Map-specific visibility presets are separate JSON files with their own identity and project/map scope.
Export the arrangement, a group, or one camera's local list to a new path. Presets cannot be overwritten;
export a replacement and explicitly adopt it in the selected scope. Adoption copies the list into
the draft, and previously saved Views retain their own snapshots.

## Explicit actor visibility

Select actors in Unreal, then **Hide selected actors** or **Always show selected actors** for the
current scope. "Always show" is the panel's name for protection. Shared, group and camera lists
compose; protection wins, including GUID/path aliases resolved to the same live actor. The capture
subject is protected automatically. The panel lists the scope's own entries, then what the active
camera's shots use ("In Orbit 1's shots: 2 hidden, 1 always shown"), and explains unresolved entries
in words, for example "Rock_01 isn't in the open level, or isn't loaded". A GUID never falls back to a
potentially reassigned path. Save views validates authored references; drafts may retain unresolved
entries for repair.

**What saved shots show** chooses the visibility output. The native panel never shows the raw
values:

| Panel choice          | Output                 | What the designer sees in the shot                      |
| --------------------- | ---------------------- | ------------------------------------------------------- |
| Level as it is        | `natural_only`         | Every actor, including hidden ones; lists are kept      |
| Without hidden actors | `authored_only`        | Hidden actors left out; subject and Always show stay in |
| Both                  | `natural_and_authored` | Two shots per view: as it is, and without hidden actors |

Sets without an `output` (saved before visibility output existed) behave like Level as it is. The
**Hide them in the viewport while piloting** toggle applies to the piloted viewport and only when
shots leave hidden actors out. The separate review panel applies configured exclusions for those
outputs; Level as it is remains unmodified. Capture applies the same lists through the shared
renderer. Actor visibility flags and map packages are not changed. Paired SceneCapture requires fixed
EV100; viewport pairs may meter the natural scene once and hold its exposure for Authored. Natural
assessment belongs to Pure; Authored-only has no natural-scene visibility score. Legacy Clear
remains a separate workflow; explicit authored output replaces its companion request for that View.

Review Set 1.5 and Capture/Run 1.7 carry authored policy and separately named artifact evidence.
Map Capture 1.2 accepts the same `capture.visibility`; live map previews use provisioning version 4.
`mapCaptureVisibilityVariants(plan, policy)` produces ordinary Pure/Authored plans, requiring fixed
exposure for a pair. Publish each returned plan as its own immutable run. Tile framing remains fixed.

## Replaceable menu integration

`CameraPanelAction`, `CameraPanelEvent`, `CameraPanelState` and `makeCameraAuthoringPanelSession` are
public package contracts. The reference menu submits revision-scoped events over unreal-rc; the host
owns durable mutations and acknowledges their outcomes. The bridge owns transient editor objects
and exposes selection, visibility resolution, camera activation, and published panel state. Studios
can replace the menu or store through those ports. Neither the Workbench nor the menu owns domain
policy, and no general distributed synchronization service is introduced here.

## Native workspace handoff

The optional menu separates preset setup from camera editing, keeps advanced settings collapsed,
and keeps the camera list beside its tabbed inspector for editing in the main viewport. **See previews**
opens a separate **Camera Previews** tab for reviewing the entire set. It displays all cameras
in a scrollable contact sheet with adjustable tile size, without four-camera paging.

Opening the review tab renders the synced set once. **Refresh all** renders it again. Completed
images stay fixed for comparison, and camera/configuration edits mark them out of date instead
of continuously rerendering during editing. Scene changes require an explicit refresh. Closing
the review tab frees its full-size images and rendering resources without ending authoring; closing
the authoring panel ends the bridge session too.

Each row in the camera list shows that camera's latest review thumbnail and subject check, for
example "Subject blocked from view". The thumbnail is the review's own readback downscaled to
160 × 90, so the list never renders anything itself; before the first review a row says "No preview
yet". A thumbnail dims and reads "out of date" once that camera's pose, hidden-actor lists, the
render policy, output or subject change. Thumbnails survive closing the review tab and are released
when the set closes (about 14 MB at the 256-camera limit).

The reusable `FUEShedCameraPreviewReview` in `UEShedCamerasEditor` queues the set (up to the
domain limit of 256 cameras), using one 640 × 360 SceneCapture at a time. Each camera receives
eight bounded settling frames with project renderer settings, then one CPU readback into a
cached transient texture. There is no PNG encoding or file/HTTP transport. The capture actor,
render target and temporal history are released before starting the next camera. Rendering
stops after the batch; hidden or minimized tabs pause it. Detach, world cleanup and entering
PIE release transient review resources. Actual completion time depends on editor/GPU load.

These are review snapshots, not final-capture evidence: bounded settling is not a convergence
guarantee, and SceneCapture may differ from the editor viewport. Project automatic exposure
applies unless fixed EV100 is selected; meter-once exposure remains a final-capture feature.
Resolved per-camera exclusions, fog, LOD scale, pose, and FOV apply. Both shows the
Without hidden actors preview, not a paired capture comparison. Unsupported visibility is shown as an
error instead of displaying an incorrect image. Previewing never moves the Level Editor viewport
or changes persistent actor visibility.

### Does each shot show the subject?

Every tile says whether its shot shows the set's subject, and the summary counts only those shots
as good, for example "Review complete · 1 shows the subject · 1 partly shows it · 14 don't show
it". After a snapshot settles, the review measures the subject on the same capture with the review
capture's own depth comparison (`depth_compare`, at most 320 × 180): a depth pass of the scene, with
the same per-camera exclusions, against a depth pass of only the subject and its child actors.
The visible fraction is classified with the same bounds as ray classification:

| Tile label                         | Measurement                                                         |
| ---------------------------------- | ------------------------------------------------------------------- |
| Subject visible                    | at least 95% of the subject's rendered pixels are in front          |
| Subject cut off by the frame edge  | as above, but part of the subject's bounds lies outside the frame   |
| Subject partly hidden · N% visible | between 5% and 95%                                                  |
| Subject blocked from view          | at most 5%; the tooltip suggests hiding the blocker or moving       |
| Subject not in the shot            | the bounds are behind the camera or entirely outside the frame      |
| Subject didn't render              | inside the frame, but the subject drew no depth                     |
| Subject not found in the level     | the arrangement's subject locator does not resolve; nothing checked |

"Didn't render" covers hidden, translucent, non-depth-writing and editor-only subjects. Bounds that
cross the camera plane are still measured from rendered depth. These remain snapshot evidence;
final capture records its own visibility.

The previews honour the set's `renderer.editorPreviews`, using the shared renderer's
editor-preview reveal: child actors that ChildActorComponents spawn for editor-only owners (for
example a spawn volume's "what spawns here" actor) are revealed only while those snapshots render
and restored afterwards, and saves never see the changed flag. A designer therefore sees the same
subject the host's capture will. When a subject didn't render and editor previews are off, the tile
says to turn on **Show editor-only previews in shots** on the Capture tab, which sets
`renderer.editorPreviews` in the set's render policy through the ordinary `render_policy` command.
Hosts need no change; older plugins without the `editorPreviews` capability already make
`CameraRenderer` report `unsupported_capability` before capture. While a set is open, render
sessions are refused with `authoring_open`. A host that keeps a live preview through
`ensureProvisionedCameras` can pass `editorPreviews: true` so that preview matches too (see
[Live previews](camera-rendering.md#live-previews)). Panel previews and the feed share the reveal,
so neither restores a child the other still shows.

Shared framing applies only to the open actor set; individual cameras retain explicit
exceptions and manual poses. Selection and save status track the host panel snapshot.

A bridge `pilot` or `select` request emits `OnEditorFocusRequested`. The first-party
menu reveals its tab on that event. Replacement menus may subscribe to the same public
delegate; the bridge does not depend on the first-party menu.
