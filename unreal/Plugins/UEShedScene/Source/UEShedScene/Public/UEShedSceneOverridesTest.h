#pragma once

#include "CoreMinimal.h"

#if WITH_DEV_AUTOMATION_TESTS
class UWorld;

namespace UEShedSceneOverridesTest
{
extern UESHEDSCENE_API TFunction<double()> Clock;
extern UESHEDSCENE_API TFunction<UWorld *()> OverrideTargetWorld;
} // namespace UEShedSceneOverridesTest
#endif
