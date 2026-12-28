#pragma once

#include "CoreMinimal.h"
#include "Engine/LevelStreaming.h"
#include "Engine/World.h"

/**
 * Whether an editor-world sublevel is still changing in a way a capture would see. The editor loads
 * every sublevel when it opens a map and shows it as the Levels panel says, so ShouldBeLoaded() (a
 * game rule: a dynamic level that is not initially loaded) must not count. A level is pending while
 * it loads or changes visibility, or while the world still has work queued to bring it to the
 * editor's own target. A level the world is not working on, failed to load or is only unloading
 * hidden content never becomes ready by waiting, so it does not block.
 */
inline bool UEShedIsEditorLevelPending(ELevelStreamingState Current, ELevelStreamingTargetState Target,
									   bool bConsidered)
{
	switch (Current)
	{
	case ELevelStreamingState::Loading:
	case ELevelStreamingState::MakingVisible:
	case ELevelStreamingState::MakingInvisible:
		return true;
	case ELevelStreamingState::Unloaded:
		return bConsidered && (Target == ELevelStreamingTargetState::LoadedNotVisible ||
							   Target == ELevelStreamingTargetState::LoadedVisible);
	case ELevelStreamingState::LoadedNotVisible:
		return bConsidered && Target == ELevelStreamingTargetState::LoadedVisible;
	case ELevelStreamingState::LoadedVisible:
		return bConsidered && Target != ELevelStreamingTargetState::LoadedVisible;
	default:
		return false;
	}
}

/**
 * The state an editor world drives a sublevel towards, as ULevelStreaming::DetermineTargetState
 * (private) decides it outside a game world: every level is loaded, shown as the Levels panel says,
 * unless the world is unloading it.
 */
inline ELevelStreamingTargetState UEShedEditorLevelTarget(ELevelStreamingState Current, bool bShowInEditor,
														  bool bUnloading)
{
	using S = ELevelStreamingState;
	using T = ELevelStreamingTargetState;
	switch (Current)
	{
	case S::Unloaded:
		return bUnloading ? T::Unloaded : T::LoadedNotVisible;
	case S::LoadedNotVisible:
		return bUnloading ? T::Unloaded : bShowInEditor ? T::LoadedVisible : T::LoadedNotVisible;
	case S::LoadedVisible:
		return bUnloading || !bShowInEditor ? T::LoadedNotVisible : T::LoadedVisible;
	case S::MakingVisible:
		return T::LoadedVisible;
	case S::Loading:
	case S::MakingInvisible:
		return T::LoadedNotVisible;
	default:
		return T::Unloaded;
	}
}

/**
 * Whether a capture must wait for this sublevel. Readiness and the render loop both ask this: a
 * level that only one of them accepts would start a capture that never draws a frame.
 */
inline bool UEShedIsLevelPending(UWorld &World, ULevelStreaming &Level)
{
	if (World.IsGameWorld())
		return Level.IsStreamingStatePending();
	const auto Current = Level.GetLevelStreamingState();
	// Outside a game world ShouldBeVisible() is the Levels panel's visibility.
	const auto Target =
		UEShedEditorLevelTarget(Current, Level.ShouldBeVisible(),
								Level.GetIsRequestingUnloadAndRemoval() || World.GetShouldForceUnloadStreamingLevels());
	return UEShedIsEditorLevelPending(Current, Target, World.IsStreamingLevelBeingConsidered(&Level));
}
