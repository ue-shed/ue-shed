#pragma once

#include "CoreMinimal.h"

#if WITH_DEV_AUTOMATION_TESTS
class UWorld;

namespace UEShedSceneOverridesTest
{
extern UESHEDSCENE_API TFunction<double()> Clock;
extern UESHEDSCENE_API TFunction<UWorld *()> OverrideTargetWorld;
// Counts full-world visibility rule scans so tests can prove refreshes are coalesced.
extern UESHEDSCENE_API int32 VisibilityRefreshes;
} // namespace UEShedSceneOverridesTest
#endif
