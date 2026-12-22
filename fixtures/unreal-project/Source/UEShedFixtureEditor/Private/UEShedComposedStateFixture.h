#pragma once
#include "CoreMinimal.h"

/// Blueprints and a map whose component state is only knowable by following archetypes and
/// composing attachment chains. Existing packages are left alone.
bool GenerateComposedStateFixture();
/// What the loaded editor reports for every scene component placed in the composed-state map.
bool WriteComposedStateEvidence(const FString& OutputDirectory);
