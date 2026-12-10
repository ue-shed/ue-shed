#pragma once
#include "CoreMinimal.h"

// Cooked-format textures (FixtureSource/Audits/cooked-textures.json) and Paper2D sprites whose
// texture changed size after they were saved.
bool GenerateTextureAuditFixtures();

// Records what Unreal builds for every audit texture on the Windows target platform and what
// Paper2D does to the sprites on load. Writes texture-cook.json and paper-sprites.json.
bool WriteTextureAuditEvidence(const FString& OutputDirectory);
