using UnrealBuildTool;

public class UEShedSceneEditor : ModuleRules
{
	public UEShedSceneEditor(ReadOnlyTargetRules Target) : base(Target)
	{
		PCHUsage = PCHUsageMode.UseExplicitOrSharedPCHs;
		PublicDependencyModuleNames.AddRange(new[] { "Core", "CoreUObject", "Engine", "Json", "UEShedScene" });
		PrivateDependencyModuleNames.AddRange(new[] { "UnrealEd", "LevelEditor", "RenderCore", "RHI" });
	}
}
