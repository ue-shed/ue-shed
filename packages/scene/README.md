# @ue-shed/scene

The application must provide `effect@^4.0.0` as a peer dependency. Reuse one compatible
Effect installation across the application and UE Shed libraries.

Composable, non-destructive Unreal scene overrides, graphics baseline locks, and render readiness
for both Editor visual automation and Runtime (Test/PIE) CPU performance testing. Requires matching
`UEShedCore` and `UEShedScene` plugins and Remote Control. Workbench is optional.

The `./browser` entry exports schemas only. Wire contracts live under
`packages/protocol/contracts/scene/overrides/v1/`.
