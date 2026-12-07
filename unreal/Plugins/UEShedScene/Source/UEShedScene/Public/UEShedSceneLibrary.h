#pragma once

#include "Kismet/BlueprintFunctionLibrary.h"
#include "UEShedSceneLibrary.generated.h"

UCLASS()
class UESHEDSCENE_API UUEShedSceneLibrary : public UBlueprintFunctionLibrary
{
	GENERATED_BODY()
  public:
	UFUNCTION(BlueprintCallable, Category = "UE Shed|Scene")
	static void ExecuteSceneOverrides(const FString &RequestJson, FString &ResultJson);
};
